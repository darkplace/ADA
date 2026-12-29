import { type WebViewNavigation, type WebViewProps, type WebViewRef, Scroll, Text, View, WebView, cleanup, host, platform, signal, token } from "nsh";
import { Button, Input, Tab, Tabs } from "nsh/base";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, IconButton, Tip, fullTip, round } from "../../ui/kit";
import { failureFor, fsFailure, openPath, revealPath } from "../../fsopen";
import { fmtBytes } from "../../format";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../../glyph";
import type { IconName } from "../../icons";
import { openPanel } from "../../panels";
import { lang, t } from "../../store";
import { LANGS } from "../../i18n";
import { Badge, ErrorBanner } from "../../ui/surfaces";

/** A tab: its address (`""` is the local start page) and the title the page reported. */
export interface BrowserTab {
  id: number;
  url: string;
  title: string;
}

export type BrowserNavigation = WebViewNavigation;

type Download = Parameters<NonNullable<WebViewProps["onDownload"]>>[0];

interface HistoryEntry {
  url: string;
  title: string;
}

const initial: BrowserTab = { id: 1, url: "", title: "" };

const tabs = signal<BrowserTab[]>([initial]);
const activeId = signal(1);
const address = signal("");
const loading = signal(false);
const canBack = signal(false);
const canForward = signal(false);
/** The last load error as `{ message, code }`, or the address the person typed that is not a web address. */
const failure = signal<{ message: string; code?: string } | "invalid" | null>(null);
/** The session's downloads, in the order they arrived: one entry per `id`. */
const downloads = signal<Download[]>([]);
/** Visited URLs in this session, most recent first. */
const sessionHistory = signal<HistoryEntry[]>([]);
const navTrail = signal<string[]>([]);
const navCursor = signal(-1);
const webviewSupported = signal(true);
/**
 * The URL the native WebView prop `src` is bound to. Only an explicit user navigation or a tab
 * switch changes it; pages navigating, redirecting or submitting forms keep their POST/redirect
 * and cookie state inside the WebView without a GET reload.
 */
const requestedSource = signal("");

/** The requested source the WebView is bound to (for tests and diagnostics). */
export const browserRequestedUrl = (): string => requestedSource();

/** Native WebKit UA per OS; elsewhere the engine's own UA stays untouched (never a fake Chrome). */
export function browserUserAgent(os: string): string | undefined {
  if (os === "macos") {
    return "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
  }
  if (os === "linux") {
    return "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
  }
  return undefined;
}

/** Persistent cookies plus the native WebKit user agent for the current platform. */
export function browserViewOptions(os: string): { incognito: boolean; userAgent?: string } {
  return { incognito: false, userAgent: browserUserAgent(os) };
}

let nextId = 2;
let page: WebViewRef | null = null;
let webviewChecked = false;
let tap: ((script: string) => void) | null = null;

/** Hears every script the panel injects (a test entry replays them; the panel itself needs no listener). */
export function tapInjections(listener: ((script: string) => void) | null): void {
  tap = listener;
}

/** Records scripts for listeners/tests when navigating or resetting to start page. */
function inject(script: string): void {
  tap?.(script);
}

/** Shows what `tab` holds: its address, or the start page. */
function load(tab: BrowserTab): void {
  inject(tab.url === "" ? startPageScript() : navigateScript(tab.url));
}

const activeTab = (): BrowserTab => tabs().find((tab) => tab.id === activeId()) ?? tabs()[0] ?? initial;

function recordHistory(url: string, title = ""): void {
  if (!/^https?:\/\//i.test(url)) return;
  const current = sessionHistory().filter((item) => item.url !== url);
  sessionHistory.set([{ url, title }, ...current].slice(0, 20));
  const trail = navTrail().slice(0, navCursor() + 1);
  if (trail.at(-1) !== url) {
    const nextTrail = [...trail, url];
    navTrail.set(nextTrail);
    navCursor.set(nextTrail.length - 1);
  }
  canBack.set(navCursor() > 0);
  canForward.set(navCursor() < navTrail().length - 1);
}

/**
 * The address a person typed as an http or https URL, or null when it is not one. A bare host
 * (`example.com`, `localhost:3000`) gets `https://`; any other scheme (`javascript:`, `file:`,
 * `data:`) and anything with spaces is refused, so the web view only ever loads web pages.
 */
export function normalizeUrl(text: string): string | null {
  const typed = text.trim();
  if (typed === "" || /\s/.test(typed)) return null;
  const hasScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(typed) || /^(javascript|data|file|about|blob|ftp|mailto|view-source):/i.test(typed);
  if (hasScheme && !/^https?:\/\//i.test(typed)) return null;
  const url = hasScheme ? typed : `https://${typed}`;
  return /^https?:\/\/[^\s/?#:@]+(:\d+)?([/?#]\S*)?$/i.test(url) ? url : null;
}

/** The script that sends the page to `url`: the web view's own navigation, as a typed address does. */
export const navigateScript = (url: string): string => `location.href=${JSON.stringify(url)}`;

/** The script that puts the local start page back into the document the web view already shows. */
export const startPageScript = (): string => `document.open();document.write(${JSON.stringify(startPage())});document.close();`;

/** The local start page's own events (an empty address, `about:blank`, a `data:` URL) are not a destination. */
const isStartUrl = (url: string): boolean => url === "" || url.startsWith("about:") || url.startsWith("data:");

const escapeHtml = (text: string): string => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/**
 * The start page the web view shows for a tab with no address: the project's own colours (the theme
 * tokens), the app's language and direction, one line that invites typing an address. No script, no
 * network and no link: the page can load nothing.
 */
export function startPage(): string {
  return renderStartPage(lang(), [token("card"), token("foreground"), token("muted-foreground")], [t("panel.browser"), t("panel.browserHint")]);
}

/** Validates every value that enters HTML or its inline stylesheet. */
export function renderStartPage(language: string, colors: string[], text: string[]): string {
  const locale = LANGS.some(({ id }) => id === language) ? language : "en";
  const dir = locale === "ar" ? "rtl" : "ltr";
  const color = (index: number) => colors[index] && !/[^#a-zA-Z0-9(),.% ]/.test(colors[index]) ? colors[index] : "inherit";
  return [
    `<!doctype html><html lang="${locale}" dir="${dir}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${escapeHtml(text[0] ?? "")}</title>`,
    `<style>html,body{height:100%;margin:0}body{-webkit-text-size-adjust:100%;text-size-adjust:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;`,
    `background:${color(0)};color:${color(1)};font:14px "Segoe UI Variable","Segoe UI",system-ui,sans-serif;text-align:center}`,
    `h1{margin:0;font-size:18px;font-weight:500}p{margin:0;font-size:12px;color:${color(2)}}</style></head>`,
    `<body><h1>${escapeHtml(text[1] ?? "")}</h1>${text[2] ? `<p>${escapeHtml(text[2])}</p>` : ""}</body></html>`,
  ].join("");
}

const fill = (text: string, values: Record<string, string>): string =>
  Object.entries(values).reduce((out, [name, value]) => out.replace(`{${name}}`, value), text);

/** What the load error says: the message, with its code when the web view gave one. */
function failureText(): string {
  const current = failure();
  if (current === null) return "";
  if (current === "invalid") return t("np.urlInvalid");
  return current.code === undefined
    ? fill(t("browser.loadFailedUrl"), { url: activeTab().url })
    : fill(t("browser.loadFailed"), { code: current.code, description: current.message });
}

/**
 * A download event from the web view: `started` adds the entry, `finished` brings its size and
 * `failed` its reason; a repeated event of the same `id` updates that entry in place.
 */
export function recordDownload(event: Download): void {
  const list = downloads();
  const at = list.findIndex((item) => item.id === event.id);
  downloads.set(at < 0 ? [...list, event] : list.map((item, index) => (index === at ? { ...item, ...event } : item)));
}

/** The downloads the panel lists, for tests and the panel's own reading. */
export const downloadList = (): Download[] => downloads();

/** Forgets the session's downloads and any open failure (tests start from a clean panel). */
export function clearDownloads(): void {
  downloads.set([]);
  if (fsFailure()?.area === "browser") fsFailure.set(null);
}

/** The state line of a download: running, finished, or failed with the reason the web view gave. */
function downloadStatus(item: Download): string {
  if (item.state === "started") return t("state.running");
  if (item.state === "finished") return t("common.ready");
  return item.message === undefined || item.message === "" ? t("builder.failed") : `${t("builder.failed")}: ${item.message}`;
}

function DownloadRow(props: { item: Download }) {
  const item = props.item;
  const failed = item.state === "failed";
  return (
    <View class="shrink-0 flex-row items-center gap-1.5 border-t border-border px-2 py-1" accessibilityLabel={`browser-download-${item.id}`}>
      <Glyph name="Download" size={GLYPH_SIZE.badge} tone={failed ? "destructive" : "neutral"} />
      <View class="min-w-0 flex-1">
        <Text class="line-clamp-1 min-w-0 text-xs text-foreground" accessibilityLabel={`browser-download-name-${item.id}`}>
          {item.filename}
        </Text>
        <Text
          class={failed ? "line-clamp-2 min-w-0 text-xs text-destructive" : "line-clamp-1 min-w-0 text-xs text-muted-foreground"}
          accessibilityLabel={`browser-download-status-${item.id}`}
        >
          {item.state === "finished" && item.bytes !== undefined ? `${downloadStatus(item)} · ${fmtBytes(item.bytes)}` : downloadStatus(item)}
        </Text>
      </View>
      {item.state === "finished" ? (
        <View class="flex-row items-center gap-0.5">
          <IconButton
            icon="FolderOpen"
            label={`browser-download-reveal-${item.id}`}
            hint={t("work.reveal")}
            size={GLYPH_SIZE.action}
            onPress={() => revealPath("browser", item.path)}
          />
          <IconButton
            icon="ExternalLink"
            label={`browser-download-open-${item.id}`}
            hint={t("common.open")}
            size={GLYPH_SIZE.action}
            onPress={() => openPath("browser", item.path)}
          />
        </View>
      ) : null}
    </View>
  );
}

function patchActive(patch: Partial<BrowserTab>): void {
  const id = activeId();
  tabs.set(tabs().map((tab) => (tab.id === id ? { ...tab, ...patch } : tab)));
}

/** Shows what the active tab holds: its address in the bar, and a fresh page's state. */
function show(tab: BrowserTab): void {
  activeId.set(tab.id);
  address.set(tab.url);
  failure.set(null);
  loading.set(false);
  canBack.set(false);
  canForward.set(false);
  requestedSource.set(tab.url);
  load(tab);
}

function openTab(): void {
  const tab: BrowserTab = { id: nextId++, url: "", title: "" };
  tabs.set([...tabs(), tab]);
  show(tab);
}

/**
 * Opens `url` in a new tab, makes it the active one and shows the Browser panel (a result of Play).
 * Only an http or https address opens; it answers whether it did.
 */
export function openBrowserUrl(url: string): boolean {
  const target = normalizeUrl(url);
  if (target === null) return false;
  const tab: BrowserTab = { id: nextId++, url: target, title: "" };
  tabs.set([...tabs(), tab]);
  show(tab);
  recordHistory(target);
  openPanel("browser");
  return true;
}

function closeTab(id: number): void {
  const list = tabs();
  const at = list.findIndex((tab) => tab.id === id);
  if (at < 0) return;
  // The last tab never closes: it goes back to the start page, as a browser's does.
  if (list.length === 1) {
    tabs.set([{ id, url: "", title: "" }]);
    show(tabs()[0] ?? initial);
    return;
  }
  const rest = list.filter((tab) => tab.id !== id);
  tabs.set(rest);
  if (id === activeId()) show(rest[Math.min(at, rest.length - 1)] ?? initial);
}

function select(tab: BrowserTab): void {
  if (tab.id !== activeId()) show(tab);
}

/** Enter in the bar: a valid web address loads in the active tab; anything else is declared. */
function submit(): void {
  const url = normalizeUrl(address());
  if (url === null) {
    failure.set("invalid");
    return;
  }
  failure.set(null);
  address.set(url);
  recordHistory(url);
  if (url === activeTab().url) {
    page?.reload();
    return;
  }
  patchActive({ url, title: "" });
  requestedSource.set(url);
  inject(navigateScript(url));
}

function visitHistoryUrl(url: string): void {
  const normalized = normalizeUrl(url);
  if (normalized === null) return;
  failure.set(null);
  address.set(normalized);
  if (normalized === activeTab().url) {
    page?.reload();
    return;
  }
  patchActive({ url: normalized, title: "" });
  requestedSource.set(normalized);
  inject(navigateScript(normalized));
  recordHistory(normalized);
}

function stepHistory(delta: number): void {
  const next = navCursor() + delta;
  const trail = navTrail();
  if (next < 0 || next >= trail.length) return;
  navCursor.set(next);
  canBack.set(next > 0);
  canForward.set(next < trail.length - 1);
  const url = trail[next] ?? "";
  address.set(url);
  patchActive({ url, title: "" });
  requestedSource.set(url);
  if (url !== "") inject(navigateScript(url));
}

function goHome(): void {
  failure.set(null);
  address.set("");
  patchActive({ url: "", title: "" });
  requestedSource.set("");
  inject(startPageScript());
}

/** The page moved: the bar and the tab follow it, unless it is the local start page or one of `about:` and `data:`. */
export function navigated(event: BrowserNavigation): void {
  loading.set(event.loading);
  canBack.set(event.canGoBack);
  canForward.set(event.canGoForward);
  // Never touch requestedSource here: internal links, redirects and form POSTs must stay in the
  // WebView without changing the src prop that would reload their URL as a GET.
  if (isStartUrl(event.url)) {
    if (event.url === "") {
      patchActive({ url: "", title: "" });
      address.set("");
    }
    return;
  }
  patchActive({ url: event.url, title: event.title });
  address.set(event.url);
  recordHistory(event.url, event.title);
}

function tabTitle(tab: BrowserTab): string {
  if (tab.url === "") return t("panel.newTab");
  return tab.title === "" ? tab.url : tab.title;
}

function NavButton(props: { icon: IconName; label: string; hint: string; onPress: () => void; disabled?: boolean }) {
  return <IconButton icon={props.icon} label={props.label} hint={props.hint} onPress={props.onPress} disabled={props.disabled} size={GLYPH_SIZE.action} />;
}

function TabStrip() {
  return (
    <View class="shrink-0 flex-row items-center gap-1 border-b border-border px-1.5 py-1" accessibilityLabel="browser-tabs">
      <Tabs indicatorClass="bottom-0 h-0.5 rounded-full bg-primary" class="min-w-0 flex-1 flex-row flex-nowrap items-center gap-1 overflow-hidden">
        {tabs().map((tab) => (
          <View class="min-w-0 flex-row items-center gap-0.5">
            <Tip tip={fullTip(tabTitle(tab))} class="min-w-0 shrink">
              <Tab
                accessibilityLabel={`browser-tab-${tab.id}`}
                selected={tab.id === activeId()}
                onPress={() => select(tab)}
                class={`min-w-0 max-w-40 flex-row items-center gap-1.5 px-1.5 py-1 hover:bg-accent/60 active:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
              >
                <Glyph name="Globe" size={GLYPH_SIZE.badge} tone={tab.id === activeId() ? "primary" : "neutral"} />
                <Text class={tab.id === activeId() ? "line-clamp-1 min-w-0 text-xs text-foreground" : "line-clamp-1 min-w-0 text-xs text-muted-foreground"}>
                  {tabTitle(tab)}
                </Text>
              </Tab>
            </Tip>
            <IconButton
              icon="X"
              label={`browser-tab-close-${tab.id}`}
              hint={t("panel.closeTab")}
              size={GLYPH_SIZE.mark}
              onPress={() => closeTab(tab.id)}
            />
          </View>
        ))}
      </Tabs>
      <NavButton icon="Plus" label="browser-new-tab" hint={t("panel.newTab")} onPress={openTab} />
    </View>
  );
}

const isOpenableUrl = (url: string): boolean => /^https?:\/\//i.test(url);

function openExternalUrl(url: string): void {
  if (!isOpenableUrl(url)) return;
  try {
    host.post("ada.shell.openUrl", { url });
  } catch {
    // Host not ready outside native shell.
  }
}

function openActiveExternal(): void {
  openExternalUrl(activeTab().url);
}

function Toolbar() {
  return (
    <ActionToolbar class="shrink-0 flex-row items-center gap-1 px-1.5 py-1" accessibilityLabel="browser-toolbar">
      <ActionToolbarGroup class="flex-row items-center gap-0.5">
        <NavButton icon="ArrowLeft" label="browser-back" hint={t("panel.back", "browser")} disabled={!canBack()} onPress={() => (webviewSupported() && page ? page.goBack() : stepHistory(-1))} />
        <NavButton icon="ArrowRight" label="browser-forward" hint={t("panel.forward")} disabled={!canForward()} onPress={() => (webviewSupported() && page ? page.goForward() : stepHistory(1))} />
        {loading() ? (
          <NavButton icon="X" label="browser-stop" hint={t("panel.stop")} onPress={() => { page?.stopLoading(); loading.set(false); }} />
        ) : (
          <NavButton icon="RotateCw" label="browser-reload" hint={t("panel.reload")} disabled={activeTab().url === ""} onPress={submit} />
        )}
        <NavButton icon="Home" label="browser-home" hint={t("panel.home")} onPress={goHome} />
      </ActionToolbarGroup>
      <ActionToolbarSeparator />
      <ActionToolbarGroup class="flex-row items-center gap-0.5">
        <NavButton icon="ExternalLink" label="browser-open-external" hint={t("panel.openExternal")} disabled={!isOpenableUrl(activeTab().url)} onPress={openActiveExternal} />
      </ActionToolbarGroup>
      <Input
        accessibilityLabel="browser-address"
        value={address()}
        onChange={(event) => address.set(event.value)}
        onSubmit={submit}
        placeholder={t("panel.browserHint")}
        class={`h-8 min-w-0 flex-1 border border-border/80 bg-input px-2.5 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
      />
    </ActionToolbar>
  );
}

/**
 * Browser: tabs, address bar with history navigation, native embedded WebKitGTK web view
 * (with fallback destination card + history when WebView is unavailable), and downloads.
 */
export function Browser() {
  // The dock keeps this panel mounted (hidden) once visited, so cleanup only runs when the app
  // truly unmounts; hiding the dock or switching panels preserves the WebView, tabs and history.
  cleanup(() => {
    page = null;
  });
  if (!webviewChecked) {
    webviewChecked = true;
    void WebView.available()
      .then((ok) => webviewSupported.set(ok))
      .catch(() => webviewSupported.set(false));
  }
  const tab = () => activeTab();
  const hasUrl = () => tab().url !== "";
  const viewOptions = browserViewOptions(platform.os);
  return (
    <View class="min-h-0 flex-1 bg-background" accessibilityLabel="panel-body-browser">
      <TabStrip />
      <Toolbar />
      {failure() === null ? null : (
        <View class="shrink-0 flex-row items-center gap-1.5 border-t border-border px-2 py-1">
          <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone="destructive" />
          <Text class="min-w-0 flex-1 text-xs text-destructive" accessibilityLabel="browser-error">
            {failureText()}
          </Text>
        </View>
      )}
      {loading() ? (
        <Text class="shrink-0 px-2 py-0.5 text-xs text-muted-foreground" accessibilityLabel="browser-loading">
          {t("tui.loading")}
        </Text>
      ) : null}
      {webviewSupported() ? (
        <View class="min-h-0 flex-1 border-t border-border">
          <WebView
            accessibilityLabel="browser-view"
            class="min-h-0 flex-1"
            src={requestedSource() !== "" ? requestedSource() : undefined}
            html={requestedSource() === "" ? startPage() : undefined}
            incognito={viewOptions.incognito}
            userAgent={viewOptions.userAgent}
            ref={(node) => {
              page = node;
            }}
            onLoadStart={(event) => {
              failure.set(null);
              loading.set(event.loading);
            }}
            onLoad={navigated}
            onNavigationStateChange={navigated}
            onError={(event) => {
              loading.set(false);
              if (event.code === "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM") {
                webviewSupported.set(false);
                return;
              }
              failure.set({ message: event.message, code: event.code });
            }}
            onDownload={recordDownload}
          />
        </View>
      ) : (
        <Scroll class="min-h-0 flex-1 border-t border-border" contentClass="gap-3 p-3" accessibilityLabel="browser-view">
          <View class={`gap-3 border border-border/70 bg-card p-4 ${round("card")}`}>
            <View class="min-w-0 flex-row flex-wrap items-center gap-2.5">
              <GlyphTile name="Globe" tone={hasUrl() ? "primary" : "neutral"} small />
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="line-clamp-1 min-w-0 text-sm font-medium text-foreground">
                  {hasUrl() ? tabTitle(tab()) : t("panel.browser")}
                </Text>
                <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">
                  {hasUrl() ? tab().url : t("panel.browserHint")}
                </Text>
              </View>
              {hasUrl() ? <Badge text={t("common.ready")} tone="info" /> : null}
            </View>
            {hasUrl() ? (
              <View class="flex-row flex-wrap items-center gap-2">
                <ActionButton
                  primary
                  small
                  icon="ExternalLink"
                  label={t("panel.openExternal")}
                  accessibilityLabel="browser-open-external-card"
                  disabled={!isOpenableUrl(tab().url)}
                  onPress={openActiveExternal}
                />
              </View>
            ) : null}
          </View>
          {sessionHistory().length === 0 ? null : (
            <View class={`overflow-hidden border border-border/70 bg-card ${round("card")}`} accessibilityLabel="browser-history">
              <View class="flex-row items-center justify-between border-b border-border/60 px-3 py-2">
                <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("settings.history")}</Text>
                <Text class="font-mono text-xs text-muted-foreground">{String(sessionHistory().length)}</Text>
              </View>
              {sessionHistory().map((item, idx) => (
                <View class={`flex-row items-center gap-2 px-3 py-2 ${idx === 0 ? "" : "border-t border-border/50"}`}>
                  <Tip tip={fullTip(item.title ? `${item.title} (${item.url})` : item.url)} class="min-w-0 flex-1">
                    <Button
                      accessibilityLabel={`browser-history-${idx}`}
                      onPress={() => visitHistoryUrl(item.url)}
                      class={`w-full min-w-0 flex-row items-center gap-2 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("chip")}`}
                    >
                      <Glyph name="Globe" size={GLYPH_SIZE.badge} tone="neutral" />
                      <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">{item.title || item.url}</Text>
                    </Button>
                  </Tip>
                  <IconButton
                    icon="ExternalLink"
                    label={`browser-history-open-${idx}`}
                    hint={t("panel.openExternal")}
                    size={GLYPH_SIZE.action}
                    onPress={() => openExternalUrl(item.url)}
                  />
                </View>
              ))}
            </View>
          )}
        </Scroll>
      )}
      {failureFor("browser") === null ? null : <ErrorBanner label="browser-download-open-error" text={failureFor("browser") ?? ""} compact />}
      {downloads().length === 0 ? null : (
        <Scroll class="max-h-40 shrink-0 overflow-hidden" accessibilityLabel="browser-downloads">
          {downloads().map((item) => (
            <DownloadRow item={item} />
          ))}
        </Scroll>
      )}
    </View>
  );
}
