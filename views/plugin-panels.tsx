import {
  Text,
  View,
  WebView,
  cleanup,
  colorScheme,
  effect,
  host,
  openUrl,
  signal,
  token,
  type JSX,
  type Tokens,
  type WebViewRef,
} from "nsh";
import { currentTask } from "./chat";
import { fmtBytes } from "./format";
import { GlyphTile, type GlyphTone } from "./glyph";
import type { IconName } from "./icons";
import { go, lang, selectedProjectId, selectedTaskId, settingsSection, snapshot, t } from "./store";
import type { PluginSummary, Snapshot } from "./types";
import { ActionButton, ActionToolbar, ActionToolbarGroup, fmt, round } from "./ui/kit";
import { Badge, ErrorBanner, SummaryLine } from "./ui/surfaces";

/*
  One installed plugin's panel, in the host's own WebView (plugin-engine P5). The host serves the
  entry's HTML through `plugin.panel.content` and answers every other panel post with one
  `plugin.panel.reply` keyed by the `rid` the post carried.

  Protocol with the page. The page talks to the frame with `window.nsh.postMessage(...)` and hears
  the frame with `window.addEventListener("message", ...)`. Every message crosses the native web
  view as a JSON string, so the page parses `event.data` and stringifies what it sends:

    page -> frame  { type: "panel:request", id, method, params }
    frame -> page  { type: "panel:response", id, result } | { type: "panel:response", id, error }
    page -> frame  { type: "panel:height", height }
    frame -> page  { type: "panel:theme", tokens }

  The frame is the only bridge: a method it does not answer with the host, the snapshot or a local
  read is refused with an error; none is answered with a made-up success. The panel renders in the
  NSH 0.9 WebView with its HTML; `baseUrl` is passed only when it is http(s) because NSH 0.9
  refuses `file://` base URLs, and navigation is locked to the served document (no web pages).
*/

/** What `plugin.panel.content` answers (`plugins/panel.rs`, `PanelContent`). */
interface PanelContent {
  pluginId: string;
  title: string;
  entry: string;
  html: string;
  baseUrl: string;
  csp: string;
  truncated: boolean;
  bytes: number;
}

interface PageReply {
  type: "panel:response";
  id: number;
  result?: unknown;
  error?: string;
}

export interface Outcome {
  ok: boolean;
  result?: unknown;
  error?: string;
}

interface Waiting {
  respond: (outcome: Outcome) => void;
}

/** The `panel:height` ceiling, the legacy frame's own (`PluginPanelFrame.tsx:101`). */
const MAX_HEIGHT = 20_000;
/** No http(s) page may load in a plugin panel: only the inline document served by the host. */
const PANEL_ALLOW_NAVIGATION: string[] = [];

/**
 * The theme tokens a panel receives: the legacy list, restricted to the ones this theme declares
 * (`theme.json` has no `chart-6`, `success-foreground`, `warning-foreground`,
 * `destructive-foreground` or `scrollbars`), so no colour is invented.
 */
const THEME_TOKENS = [
  "background",
  "foreground",
  "card",
  "card-foreground",
  "popover",
  "popover-foreground",
  "primary",
  "primary-foreground",
  "secondary",
  "secondary-foreground",
  "muted",
  "muted-foreground",
  "accent",
  "accent-foreground",
  "destructive",
  "success",
  "warning",
  "border",
  "input",
  "ring",
  "chart-1",
  "chart-2",
  "chart-3",
  "chart-4",
  "chart-5",
  "radius",
  "font-sans",
  "font-mono",
] as const satisfies readonly (keyof Tokens)[];

/**
 * Every panel request in flight, keyed by the `rid` the host echoes. Each panel owns its bridge
 * (so unmounting or reloading drops only its own pending calls) while all bridges share one `rid`
 * sequence, so two plugin panels on screen never answer each other's replies.
 */
export interface PanelBridge {
  request(op: string, body: Record<string, unknown>, respond: (outcome: Outcome) => void): void;
  settle(reply: { rid?: unknown; ok?: unknown; data?: unknown; error?: unknown }): void;
  clear(): void;
}

/** One id sequence for every panel bridge: two panels on screen never share a `rid`. */
let nextRequest = 1;
const liveBridges = new Set<PanelBridge>();

/** Posts one panel call and hands its answer to `respond`; a refused post answers at once. */
export function createPanelBridge(post: (name: string, data: Record<string, unknown>) => void): PanelBridge {
  const pending = new Map<number, Waiting>();
  return {
    request(op, body, respond) {
      const rid = nextRequest++;
      pending.set(rid, { respond });
      try {
        // `rid` goes last so a body field can never replace the id the host echoes.
        post(`plugin.panel.${op}`, { ...body, rid });
      } catch (error) {
        pending.delete(rid);
        respond({ ok: false, error: failureText(error) });
      }
    },
    settle(reply) {
      const rid = typeof reply?.rid === "number" ? reply.rid : -1;
      const waiting = pending.get(rid);
      if (waiting === undefined) return;
      pending.delete(rid);
      if (reply.ok === true) waiting.respond({ ok: true, result: reply.data });
      // A malformed reply is a refusal with no text of ours: every `ok: false` the host sends carries
      // the error it raised, and an empty one must not become an invented sentence.
      else waiting.respond({ ok: false, error: typeof reply.error === "string" ? reply.error : "" });
    },
    clear() {
      pending.clear();
    },
  };
}

let pendingFilePick: { owner: object; respond: (outcome: Outcome) => void } | null = null;

/** Starts the one pending file picker for `owner`; false when another panel already asked. */
export function beginPanelFilePick(owner: object, respond: (outcome: Outcome) => void): boolean {
  if (pendingFilePick !== null) return false;
  pendingFilePick = { owner, respond };
  return true;
}

/** Forgets the file picker callback of `owner` (unmount or reload), never another panel's. */
export function clearPanelFilePick(owner: object): void {
  if (pendingFilePick?.owner === owner) pendingFilePick = null;
}

function settlePanelFilePick(outcome: Outcome): void {
  const pick = pendingFilePick;
  pendingFilePick = null;
  pick?.respond(outcome);
}

function failureText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Directives the host policy does not declare yet: `base-uri` and `form-action` only narrow
 * unrelated surfaces (inline script/style, data: image/font and the loopback connect-src stay).
 */
export function policyExtras(policy: string): string[] {
  const base = policy.trim();
  if (base === "") return [];
  const directives = base
    .split(";")
    .map((directive) => directive.trim())
    .filter(Boolean);
  const names = new Set(directives.map((directive) => directive.split(/\s+/)[0]!.toLowerCase()));
  const extra: string[] = [];
  if (!names.has("base-uri")) extra.push("base-uri 'none'");
  if (!names.has("form-action")) extra.push("form-action 'none'");
  return extra;
}

export function panelPolicy(policy: string): string {
  const base = policy.trim();
  if (base === "") return "";
  const extra = policyExtras(base);
  return extra.length === 0 ? base : `${base.replace(/;\s*$/, "")}; ${extra.join("; ")}`;
}

/**
 * Puts the policy the host returned at the start of the document, after a leading doctype when
 * there is one. The host policy stays verbatim in its own meta; any security extras go in a
 * second meta (CSP policies combine by intersection). It never searches for `<head>`, so a
 * comment or script containing that text cannot swallow the metadata.
 */
export function withPolicy(html: string, policy: string): string {
  const base = policy.trim();
  if (base === "") return html;
  const escape = (value: string): string => value.replace(/&/g, "&amp;").replace(/"/g, "&quot;");
  const hostMeta = `<meta http-equiv="Content-Security-Policy" content="${escape(base)}">`;
  const extra = policyExtras(base);
  const extraMeta = extra.length === 0
    ? ""
    : `<meta http-equiv="Content-Security-Policy" content="${escape(extra.join("; "))}">`;
  const meta = hostMeta + extraMeta;
  const doctype = /^(?:\uFEFF)?\s*<!doctype\b[^>]*>/i.exec(html);
  const at = doctype === null ? 0 : doctype[0].length;
  return html.slice(0, at) + meta + html.slice(at);
}

/** The base URL the WebView may receive: NSH 0.9 refuses non-http(s) base URLs. */
export function safeWebviewBaseUrl(value: string | undefined): string | undefined {
  const url = (value ?? "").trim();
  return /^https?:\/\//i.test(url) ? url : undefined;
}

export interface PanelNavigationGuard {
  /** The served document URL, or `about:blank` for inline HTML without a base URL. */
  expected: string;
  /** The allowed http(s) base URL, when the WebView received one. */
  base: string | null;
  blocked: boolean;
}

export function createPanelNavigationGuard(baseUrl: string | undefined): PanelNavigationGuard {
  const base = safeWebviewBaseUrl(baseUrl) ?? null;
  return { expected: base ?? "about:blank", base, blocked: false };
}

/** Accepts only the served inline document (or its allowed base URL); anything else blocks it. */
export function allowPanelNavigation(guard: PanelNavigationGuard, url: string): boolean {
  if (guard.blocked) return false;
  const value = (url ?? "").trim();
  const withoutHash = value.split("#")[0] ?? "";
  const expected = guard.expected.split("#")[0] ?? guard.expected;
  if (
    value === ""
    || value === "about:blank"
    || value === guard.expected
    || (value.includes("#") && withoutHash === expected)
  ) {
    return true;
  }
  guard.blocked = true;
  return false;
}

export function blockPanelNavigation(guard: PanelNavigationGuard): void {
  guard.blocked = true;
}

export function panelNavigationTrusted(guard: PanelNavigationGuard): boolean {
  return !guard.blocked;
}

/** The protocol of one panel page, gated so a navigation away never reaches the dispatcher. */
export function receivePanelPageMessage(
  pluginId: string,
  raw: unknown,
  context: PanelMessageContext,
  effects: PanelMessageEffects,
  guard: PanelNavigationGuard,
): void {
  if (!panelNavigationTrusted(guard)) return;
  dispatchPanelMessage(pluginId, raw, context, effects);
}

/**
 * The port a page asks the VNC bridge for. The legacy read `Number(params.port)` and clamped it to
 * `1024..65535` with `5900` when it was missing or not a number (`main/panel/vnc.ts:57-58`); the
 * same coercion happens here so the host always receives a number and never has to guess.
 */
export function vncPort(value: unknown): number {
  const asked = typeof value === "number" ? value : Number(value);
  const port = Number.isFinite(asked) ? asked : 5900;
  return Math.min(65_535, Math.max(1024, Math.floor(port) || 5900));
}

/** The current project of the open task, else the one the screens have selected. */
function projectKey(): string | null {
  return currentTask()?.projectId ?? selectedProjectId();
}

function projectFolder(): string {
  const id = projectKey();
  return snapshot().projects.find((project) => project.id === id)?.folder ?? "";
}

export interface PanelMessageContext {
  language: string;
  projectId: string | null;
  taskId: string | null;
  projectFolder: string;
  snapshot: Snapshot;
}

export interface PanelMessageEffects {
  request: (op: string, body: Record<string, unknown>, respond: (outcome: Outcome) => void) => void;
  reply: (id: number, result: unknown) => void;
  fail: (id: number, error: string) => void;
  setHeight: (height: number) => void;
  pickFile: (respond: (outcome: Outcome) => void) => void;
  vncStarted?: () => void;
  vncStopped?: () => void;
}

export interface PanelLifecycle {
  markVncStarted(): void;
  markVncStopped(): void;
  /** Posts `plugin.panel.vnc.stop` once when this panel had started a VNC bridge. */
  stopVnc(): void;
}

/** Per-panel VNC lifetime: a start marks it open and cleanup/reload closes it idempotently. */
export function createPanelLifecycle(pluginId: string, request: PanelBridge["request"]): PanelLifecycle {
  let started = false;
  return {
    markVncStarted() {
      started = true;
    },
    markVncStopped() {
      started = false;
    },
    stopVnc() {
      if (!started) return;
      started = false;
      request("vnc.stop", { pluginId }, () => {});
    },
  };
}

/** Reads one page message and answers its `panel:request` with the host's answer or error. */
export function dispatchPanelMessage(
  pluginId: string,
  raw: unknown,
  context: PanelMessageContext,
  effects: PanelMessageEffects,
): void {
  if (typeof raw !== "string") return;
  let message: unknown;
  try {
    message = JSON.parse(raw);
  } catch {
    return;
  }
  if (!isRecord(message)) return;

  if (message.type === "panel:height") {
    if (typeof message.height !== "number" || !Number.isFinite(message.height)) return;
    const next = Math.min(Math.ceil(message.height), MAX_HEIGHT);
    if (next > 0) effects.setHeight(next);
    return;
  }
  if (message.type !== "panel:request") return;
  if (typeof message.id !== "number" || typeof message.method !== "string") return;

  const id = message.id;
  const method = message.method;
  const params = isRecord(message.params) ? message.params : {};
  const asked = (op: string, body: Record<string, unknown>): void =>
    effects.request(op, body, (outcome) => {
      if (outcome.ok) effects.reply(id, outcome.result);
      else effects.fail(id, outcome.error ?? "");
    });

  switch (method) {
    // The host owns these: it reads the plugin folder, its `data/` and its configuration, runs
    // the tool and validates what a link may reach.
    case "context":
      return asked("context", {
        pluginId,
        ...(context.projectId === null ? {} : { projectId: context.projectId }),
        ...(context.taskId === null ? {} : { taskId: context.taskId }),
      });
    case "config":
      return isRecord(params.patch)
        ? asked("config", { pluginId, patch: params.patch })
        : asked("config", { pluginId });
    case "saveConfig":
      return asked("config", {
        pluginId,
        patch: isRecord(params.patch) ? params.patch : {},
      });
    case "data": {
      const op = typeof params.op === "string" ? params.op : "";
      if (op === "list") return asked("data", { pluginId, op: "list" });
      if (op === "read") {
        return asked("data", {
          pluginId,
          op: "read",
          path: String(params.path ?? params.name ?? ""),
        });
      }
      if (op === "write") {
        return asked("data", {
          pluginId,
          op: "write",
          path: String(params.path ?? params.name ?? ""),
          data: String(params.data ?? params.content ?? ""),
        });
      }
      return effects.fail(id, t("panel.unknownRequest"));
    }
    case "listData":
      return asked("data", { pluginId, op: "list" });
    case "readData":
      return asked("data", {
        pluginId,
        op: "read",
        path: String(params.name ?? params.path ?? ""),
      });
    case "writeData":
      return asked("data", {
        pluginId,
        op: "write",
        path: String(params.name ?? params.path ?? ""),
        data: String(params.content ?? params.data ?? ""),
      });
    case "tool":
      return asked("tool", {
        pluginId,
        tool: String(params.tool ?? ""),
        args: isRecord(params.args) ? params.args : {},
      });
    case "messages":
      return asked("messages", { pluginId, language: context.language });
    case "openExternal":
      return asked("open", {
        pluginId,
        kind: "external",
        target: String(params.url ?? ""),
      });
    case "openFolder":
      return asked("open", {
        pluginId,
        kind: "folder",
        target: String(params.path ?? context.projectFolder),
      });

    // The VNC bridge (plugin-engine P7): the host opens a loopback WebSocket in front of the
    // port and answers `{ url, port }`; stopping it answers `{ stopped }`. A failure travels
    // back to the page as this request's `panel:response` error, never as a made-up success.
    case "vncStart":
    case "vnc.start":
      effects.vncStarted?.();
      return asked("vnc.start", { pluginId, port: vncPort(params.port) });
    case "vncStop":
    case "vnc.stop":
      effects.vncStopped?.();
      return asked("vnc.stop", { pluginId });

    // The snapshot the views already hold, as `listPlugins()`, `getProject` and `getSettings`
    // served the legacy frame.
    case "project": {
      const found =
        context.projectId === null
          ? undefined
          : context.snapshot.projects.find((project) => project.id === context.projectId);
      return found === undefined
        ? effects.fail(id, t("builder.noProject"))
        : effects.reply(id, found);
    }
    case "task": {
      const found =
        context.taskId === null
          ? undefined
          : context.snapshot.tasks.find((task) => task.id === context.taskId);
      return found === undefined ? effects.fail(id, t("panel.noTask")) : effects.reply(id, found);
    }
    case "plugins":
      return effects.reply(id, context.snapshot.plugins ?? []);
    case "settings":
      return effects.reply(id, context.snapshot.settings);
    case "analysis": {
      if (context.projectId === null) return effects.fail(id, t("builder.noProject"));
      return effects.reply(
        id,
        (context.snapshot.analyses ?? []).filter((analysis) => analysis.projectId === context.projectId),
      );
    }
    case "pickFile":
      return effects.pickFile((outcome) => {
        if (outcome.ok) effects.reply(id, outcome.result ?? null);
        else effects.fail(id, outcome.error ?? "");
      });
    // PDF export belongs to a plugin not ported yet; the other legacy methods have no host here.
    case "pdf":
    case "verdict":
    case "promptPacks":
      return effects.fail(id, t("common.notReady"));

    default:
      return effects.fail(id, t("panel.unknownRequest"));
  }
}

/**
 * One plugin panel and its protocol. It asks the host for the entry once, paints it in a WebView
 * that runs its scripts, and answers the page's requests from the host or the snapshot.
 */
export function PluginPanel(props: { pluginId: string }) {
  const content = signal<PanelContent | null>(null);
  const failure = signal(false);
  const webviewError = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  /** Set by a `panel:height` the page sent: the frame grows to it, up to `MAX_HEIGHT`. */
  const height = signal<number | null>(null);
  let page: WebViewRef | null = null;
  let alive = true;
  const owner = {};
  const panelBridge = createPanelBridge((name, data) => host.post(name, data));
  liveBridges.add(panelBridge);
  let navigationGuard = createPanelNavigationGuard("");
  const lifecycle = createPanelLifecycle(props.pluginId, (op, body, respond) => panelBridge.request(op, body, respond));

  cleanup(() => {
    alive = false;
    lifecycle.stopVnc();
    panelBridge.clear();
    liveBridges.delete(panelBridge);
    clearPanelFilePick(owner);
    page = null;
  });

  const post = (payload: unknown): void => {
    if (page === null) return;
    try {
      page.postMessage(JSON.stringify(payload));
    } catch {
      // The page is gone; its request has no one to answer.
    }
  };

  const reply = (id: number, result: unknown): void => {
    const message: PageReply = { type: "panel:response", id, result };
    post(message);
  };

  const fail = (id: number, error: string): void => {
    const message: PageReply = { type: "panel:response", id, error };
    post(message);
  };

  /** The tokens the page's own controls use, as the frame read them at send time. */
  const theme = (): Record<string, string> => {
    const tokens: Record<string, string> = {};
    for (const name of THEME_TOKENS) {
      const value = token(name);
      // A length is a number of points in `token()`; the page's CSS needs a length.
      tokens[`--${name}`] = typeof value === "number" ? `${value}px` : value;
    }
    tokens["color-scheme"] = colorScheme();
    return tokens;
  };

  const sendTheme = (): void => post({ type: "panel:theme", tokens: theme() });

  // The first theme goes on load (the page has no listener before that); a theme change after it
  // sends the new tokens to the page already on screen.
  effect(sendTheme);

  const loadContent = (): void => {
    failure.set(false);
    webviewError.set(null);
    lifecycle.stopVnc();
    panelBridge.clear();
    clearPanelFilePick(owner);
    content.set(null);
    height.set(null);
    navigationGuard = createPanelNavigationGuard("");
    panelBridge.request("content", { pluginId: props.pluginId }, (outcome) => {
      if (!alive) return;
      const data = outcome.ok ? outcome.result : null;
      if (isRecord(data) && typeof data.html === "string") {
        const loaded = data as unknown as PanelContent;
        navigationGuard = createPanelNavigationGuard(loaded.baseUrl);
        content.set(loaded);
        return;
      }
      failure.set(true);
    });
  };

  effect(loadContent);

  const noteNavigation = (url: string): boolean => {
    if (allowPanelNavigation(navigationGuard, url)) return true;
    webviewError.set(fmt(t("browser.loadFailedUrl"), { url }));
    return false;
  };

  const receive = (event: { data: string }): void => {
    receivePanelPageMessage(
      props.pluginId,
      event.data,
      {
        language: lang(),
        projectId: projectKey(),
        taskId: selectedTaskId(),
        projectFolder: projectFolder(),
        snapshot: snapshot(),
      },
      {
        request: (op, body, respond) =>
          panelBridge.request(op, body, (outcome) => {
            if (alive) respond(outcome);
          }),
        reply,
        fail,
        setHeight: (next) => height.set(next),
        vncStarted: () => lifecycle.markVncStarted(),
        vncStopped: () => lifecycle.markVncStopped(),
        pickFile: (respond) => {
          if (!beginPanelFilePick(owner, respond)) {
            respond({ ok: false, error: t("common.notReady") });
            return;
          }
          try {
            host.post("ada.fs.pickFile", { multiple: false });
          } catch (error) {
            clearPanelFilePick(owner);
            respond({ ok: false, error: failureText(error) });
          }
        },
      },
      navigationGuard,
    );
  };

  const summary = (): PluginSummary | undefined =>
    (snapshot().plugins ?? []).find((entry) => entry.id === props.pluginId);

  const localUrl = (): string | null => {
    const base = content()?.baseUrl?.trim() ?? "";
    if (/^https?:\/\//i.test(base)) return base;
    const adapterUrl = summary()?.providerAdapters?.[0]?.baseUrl?.trim() ?? "";
    return /^https?:\/\//i.test(adapterUrl) ? adapterUrl : null;
  };

  const title = (): string =>
    content()?.title || summary()?.panel?.title || summary()?.name || props.pluginId;

  const openPluginFolder = (): void => {
    actionError.set(null);
    panelBridge.request(
      "open",
      { pluginId: props.pluginId, kind: "folder", target: projectFolder() },
      (outcome) => {
        if (!alive || outcome.ok) return;
        actionError.set(outcome.error ?? t("common.notReady"));
      },
    );
  };

  const viewClass = (): string =>
    height() === null
      ? `min-h-0 h-full w-full flex-1 border border-border/70 bg-card ${round("card")}`
      : `min-w-0 w-full shrink-0 border border-border/70 bg-card ${round("card")}`;

  return (
    <View class="min-h-0 min-w-0 flex-1 gap-3 p-3" accessibilityLabel="plugin-panel">
      {failure() ? (
        <ErrorBanner compact label="plugin-panel-error" text={t("plugins.failed")} />
      ) : null}
      {webviewError() === null ? null : (
        <ErrorBanner compact label="plugin-panel-webview-error" text={webviewError() ?? ""} />
      )}
      <View
        accessibilityLabel="plugin-panel-info"
        class={`gap-3 border border-border/70 bg-card p-3.5 ${round("card")}`}
      >
        <View class="flex-row items-center gap-2.5">
          <GlyphTile name={pluginIcon(summary()?.panel?.icon)} tone={pluginTone(summary()?.panel?.tone)} small />
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="line-clamp-1 text-sm font-medium text-foreground">{title()}</Text>
            {summary()?.description ? (
              <Text class="line-clamp-2 text-xs text-muted-foreground">{summary()!.description}</Text>
            ) : null}
          </View>
          {summary() ? (
            <Badge
              text={summary()!.enabled ? t("common.ready") : t("settings.notifications.disabled")}
              tone={summary()!.enabled ? "ok" : "neutral"}
            />
          ) : null}
        </View>
        <View class="gap-1 border-t border-border/50 pt-2">
          {summary()?.version ? <SummaryLine label={t("settings.version")} value={`v${summary()!.version}`} /> : null}
          {content()?.entry ? <SummaryLine label={t("plugins.panelLabel")} value={content()!.entry} /> : null}
          {content() ? <SummaryLine label={t("integrations.local.size")} value={fmtBytes(content()!.bytes)} /> : null}
          {localUrl() !== null ? <SummaryLine label={t("settings.baseUrl")} value={localUrl()!} /> : null}
          {summary() ? (() => {
            const s = summary()!;
            const hooksCount = Array.isArray(s.hooks) ? s.hooks.length : typeof s.hooks === "number" ? s.hooks : 0;
            return (
              <SummaryLine
                label={t("plugins.details")}
                value={[
                  s.tools > 0 ? `${s.tools} ${t("plugins.tools")}` : "",
                  s.prompts > 0 ? fmt(t("plugins.promptsCount"), { n: s.prompts }) : "",
                  hooksCount > 0 ? fmt(t("plugins.hooksCount"), { n: hooksCount }) : "",
                ]
                  .filter(Boolean)
                  .join(" · ") || "—"}
              />
            );
          })() : null}
        </View>
        <ActionToolbar accessibilityLabel={`plugin-panel-actions-${props.pluginId}`} class="flex-row flex-wrap items-center gap-1.5">
          <ActionToolbarGroup class="flex-row flex-wrap items-center gap-1.5">
            {localUrl() === null ? null : (
              <ActionButton
                primary
                small
                icon="ExternalLink"
                label={t("panel.openExternal")}
                accessibilityLabel={`plugin-panel-open-url-${props.pluginId}`}
                onPress={() => void openUrl(localUrl()!).catch(() => undefined)}
              />
            )}
            <ActionButton
              small
              icon="RefreshCw"
              label={t("common.refresh")}
              accessibilityLabel={`plugin-panel-refresh-${props.pluginId}`}
              onPress={loadContent}
            />
            {projectFolder() === "" ? null : (
              <ActionButton
                small
                icon="FolderOpen"
                label={t("common.openFolder")}
                accessibilityLabel={`plugin-panel-folder-${props.pluginId}`}
                onPress={openPluginFolder}
              />
            )}
            <ActionButton
              small
              icon="Settings2"
              label={t("providers.configure")}
              accessibilityLabel={`plugin-panel-settings-${props.pluginId}`}
              onPress={() => {
                settingsSection.set("plugins");
                go("settings");
              }}
            />
          </ActionToolbarGroup>
        </ActionToolbar>
        {actionError() === null ? null : <ErrorBanner compact label="plugin-panel-action-error" text={actionError() ?? ""} />}
      </View>
      {content() === null ? null : (
        <WebView
          accessibilityLabel="plugin-panel-page"
          class={viewClass()}
          style={height() === null ? undefined : { height: height() ?? 0 }}
          html={withPolicy(content()?.html ?? "", content()?.csp ?? "")}
          baseUrl={safeWebviewBaseUrl(content()?.baseUrl)}
          allowNavigation={PANEL_ALLOW_NAVIGATION}
          javaScriptEnabled
          scrollable
          ref={(node) => {
            page = node;
          }}
          onMessage={receive}
          onLoadStart={(event) => {
            noteNavigation(event.url);
          }}
          onLoad={(event) => {
            if (noteNavigation(event.url)) sendTheme();
          }}
          onNavigationStateChange={(event) => {
            noteNavigation(event.url);
          }}
          onError={(event) => {
            blockPanelNavigation(navigationGuard);
            const code = event.code ?? "";
            const description = event.message ?? "";
            webviewError.set(fmt(t("browser.loadFailed"), { code, description }));
          }}
        />
      )}
    </View>
  );
}

// ---- The panel's place in the dock -------------------------------------------------------------

/** The manifest's `panel.icon` names, as the Lucide marks of `icons.ts`. */
const PLUGIN_ICONS: Record<string, IconName> = {
  plug: "Plug",
  shield: "ShieldAlert",
  bug: "Bug",
  globe: "Globe",
  file: "File",
  key: "KeyRound",
  code: "Code",
  target: "Target",
  fingerprint: "Fingerprint",
  flask: "FlaskConical",
  brain: "Brain",
  activity: "Activity",
  scroll: "ScrollText",
  monitor: "MonitorPlay",
};

/** The manifest's `panel.tone`, as the tones of `glyph.ts` (`rose` is this theme's destructive). */
const PLUGIN_TONES: Record<string, GlyphTone> = {
  primary: "primary",
  success: "success",
  warning: "warning",
  violet: "violet",
  rose: "destructive",
};

/** A manifest icon name, mapped to the catalogue; an unknown one is the legacy `plug` fallback. */
function pluginIcon(name: string | undefined): IconName {
  return PLUGIN_ICONS[name ?? "plug"] ?? "Plug";
}

/** A manifest tone, mapped to the palette; an unknown one is the legacy `violet` fallback. */
function pluginTone(tone: string | undefined): GlyphTone {
  return PLUGIN_TONES[tone ?? "violet"] ?? "violet";
}

/** The plugin a panel id names: `plugin:<pluginId>`, or `null` when it is not a plugin panel. */
function pluginToken(id: string): string | null {
  return id.startsWith("plugin:") ? id.slice("plugin:".length) : null;
}

/**
 * The body of a `plugin:<id>` panel, resolved from the id alone: the host serves the entry's HTML
 * and answers the page's requests. Anything else is not a plugin panel and draws no body.
 */
export function pluginBody(id: string): JSX.Element | null {
  const pluginId = pluginToken(id);
  return pluginId === null || pluginId === "" ? null : <PluginPanel pluginId={pluginId} />;
}

/** The header of a `plugin:<id>` panel: its title and mark from the store's manifest. */
export function pluginFace(id: string): { title: string; icon: IconName; tone: GlyphTone } | null {
  const pluginId = pluginToken(id);
  if (pluginId === null) return null;
  const plugin = (snapshot().plugins ?? []).find((entry) => entry.id === pluginId);
  if (plugin === undefined) return null;
  return {
    title: plugin.panel?.title ?? plugin.name,
    icon: pluginIcon(plugin.panel?.icon),
    tone: pluginTone(plugin.panel?.tone),
  };
}

/**
 * The transport of the plugin panels: the host's answers to their pages, and the installed list
 * the shell sends when it changes. The rail and its registry belong to the host; a view only draws
 * the body of the `plugin:<id>` the shell has open, and nothing is registered in a rail here.
 */
export function connectPluginPanels(): void {
  host.on<{ rid?: unknown; ok?: unknown; data?: unknown; error?: unknown }>("plugin.panel.reply", (reply) => {
    for (const live of Array.from(liveBridges)) live.settle(reply);
  });
  host.on<{ action?: unknown; paths?: unknown; files?: { path?: unknown }[]; cancelled?: unknown; error?: unknown }>(
    "ada.fs.picked",
    (data) => {
      if (pendingFilePick === null || data?.action !== "ada.fs.pickFile") return;
      if (data.cancelled) {
        settlePanelFilePick({ ok: true, result: null });
        return;
      }
      if (typeof data.error === "string" && data.error !== "") {
        settlePanelFilePick({ ok: false, error: data.error });
        return;
      }
      const fromFiles = Array.isArray(data.files) ? data.files.find((f) => typeof f?.path === "string")?.path : undefined;
      const fromPaths = Array.isArray(data.paths) ? data.paths.find((p): p is string => typeof p === "string") : undefined;
      settlePanelFilePick({ ok: true, result: typeof fromFiles === "string" ? fromFiles : (fromPaths ?? null) });
    },
  );
  // The shell sends the installed list under `plugins` only when it changed (`ui.rs:1305-1317`).
  host.on<{ plugins?: unknown }>("plugins", (data) => {
    if (!Array.isArray(data?.plugins)) return;
    snapshot.set({ ...snapshot(), plugins: data.plugins as PluginSummary[] });
  });
}
