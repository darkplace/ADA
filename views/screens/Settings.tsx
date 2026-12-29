// Settings: the legacy grouped sidebar and a content pane of cards of rows (specs/desktop-ui R1.32).
// Every change saves at once and the header shows only the save state. Every page is ported except Malware Lab;
// Models embeds the finished provider catalog and key management, and the real controls of its extras.
import { Scroll, Text, View } from "nsh";
import { Button, Select, Tab, Tabs } from "nsh/base";
import { centerWidth } from "../panels";
import { openSetupAgain } from "../setup";
import type { GlyphTone } from "../glyph";
import { SelectTrigger } from "../ui/inputs";
import { ActionButton, DISABLED, FOCUS, HEADER_STACK_BELOW, round, type MarkName, Icon } from "../ui/kit";
import { TonePanel } from "../ui/surfaces";
import { SETTINGS_TOP_SECTIONS, animated, settingsError, settingsRoute, settingsSection, settingsStatus, t } from "../store";
import { About } from "./settings/About";
import { Assets, Builder, Integrations, Plugins } from "./settings/BuilderEngines";
import { Chat } from "./settings/Chat";
import { Appearance, General } from "./settings/General";
import { Notifications } from "./settings/Notifications";
import { Models } from "./settings/Providers";
import { Shortcuts } from "./settings/Shortcuts";
import { WorkspaceProjects, WorkspaceSessions } from "./settings/WorkspaceData";
import { Motores, Specialist } from "./settings/WorkspaceEngines";
import { Usage } from "./settings/Usage";
import { GLYPH_SIZE, GlyphTile, Glyph } from "../glyph";
import { PICKER_ITEM, PICKER_POPUP } from "./settings/controls";

const ICON: Record<string, MarkName> = {
  general: "settings",
  appearance: "palette",
  chat: "message",
  notifications: "bell",
  shortcuts: "command",
  usage: "wallet",
  about: "info",
  debug: "bug",
  projects: "folder",
  sessions: "history",
  motores: "network",
  models: "cpu",
  specialist: "bot",
  builder: "hammer",
  integrations: "plug",
  assets: "boxes",
  plugins: "puzzle",
  malware: "shield",
};

const cap = (id: string): string => `${id[0].toUpperCase()}${id.slice(1)}`;
const SECTION_KEYS: Partial<Record<string, string>> = {
  builder: "builder.tab.build",
  motores: "models.models",
  projects: "settings.tab.projects",
  sessions: "settings.tab.sessions",
  specialist: "builder.backend",
};
const sectionLabel = (id: string): string => id === "debug" ? t("secDebug") : t(SECTION_KEYS[id] ?? `sec${cap(id)}`);

/** The tone each section's mark carries in the nav, as the legacy `GROUPS` gives it. */
const TONE: Record<string, GlyphTone> = {
  general: "primary",
  appearance: "violet",
  chat: "success",
  notifications: "warning",
  shortcuts: "violet",
  usage: "success",
  about: "primary",
  projects: "warning",
  sessions: "violet",
  motores: "primary",
  models: "primary",
  specialist: "violet",
  builder: "warning",
  integrations: "primary",
  assets: "violet",
  plugins: "rose",
};

/** "Settings" and, beside it, Saving… / Saved; at the end, the wizard's door, as the legacy header. */
export function SettingsHeader() {
  // The measured point where the title and the action stop sharing a row: under it, the action
  // takes its own row instead of being painted over the title (`HEADER_STACK_BELOW`).
  const stacked = (): boolean => centerWidth() < HEADER_STACK_BELOW;
  return (
    <View class={stacked() ? "w-full min-w-0 flex-col items-stretch gap-2" : "w-full min-w-0 flex-row flex-wrap items-center justify-between gap-3"}>
      <View class="min-w-0 flex-row flex-wrap items-center gap-2.5">
        <GlyphTile name="Settings" tone="primary" small />
        <Text class="min-w-0 text-xl font-semibold tracking-tight text-foreground" accessibilityLabel="screen-title">
          {t("nav.settings")}
        </Text>
        <View class="min-h-6 flex-row items-center gap-1.5" accessibilityLabel="save-status">
          {settingsStatus() === "saving" ? <Icon name="loader" size={GLYPH_SIZE.badge} /> : null}
          {settingsStatus() === "saved" ? <Icon name="check" size={GLYPH_SIZE.badge} tone="success" /> : null}
          <Text class="text-xs text-muted-foreground">
            {settingsStatus() === "saving" ? t("settings.saving", "settings") : settingsStatus() === "saved" ? t("settings.saved") : ""}
          </Text>
        </View>
      </View>
      <View class={stacked() ? "self-start" : "shrink-0"}>
        <ActionButton icon="Wand2" label={t("settings.runSetup")} onPress={openSetupAgain} />
      </View>
    </View>
  );
}

/** The sections' nav is narrower where the centre is, so the pane keeps its room (`centerWidth`). */
const NAV_WIDE = 224;
const NAV_NARROW = 176;
const NAV_NARROW_BELOW = 700;
const navWidth = (): number => (centerWidth() < NAV_NARROW_BELOW ? NAV_NARROW : NAV_WIDE);

/**
 * The nav becomes the legacy's picker where the centre cannot hold it beside a pane the section
 * cards fit in. `HEADER_STACK_BELOW` is the measured row: under it the title's action also stops
 * sharing the row, so the whole Settings top reflows once, not in two different places.
 */
const navAsPicker = (): boolean => centerWidth() < HEADER_STACK_BELOW;

/**
 * The nav's own bar. The section list is taller than the pane at 800 and below, and the app's
 * scrollbar setting hides bars until the wheel moves: without this one Plugins sits below the fold
 * with nothing saying the list continues. A bar that never shows while every section fits.
 */
const NAV_SCROLLBAR = {
  mode: "always",
  vertical: {
    class: "absolute inset-y-0 end-0 w-2.5 p-0.5",
    thumbClass: "w-full rounded-full bg-foreground/30 hover:bg-foreground/50",
  },
} as const;

function Nav() {
  const currentTop = (): string => settingsRoute(settingsSection()).top;
  return (
    <Scroll
      class="min-h-0 shrink-0 border-r border-border/80 bg-card/60"
      style={{ width: navWidth() }}
      contentClass="gap-1 px-2 py-3"
      scrollbar={NAV_SCROLLBAR}
      accessibilityLabel="settings-nav"
    >
      {SETTINGS_TOP_SECTIONS.map((section) => {
        const active = (): boolean => currentTop() === section.id;
        return (
          <Button
            accessibilityLabel={sectionLabel(section.id)}
            selected={active()}
            onPress={() => settingsSection.set(section.tabs[0])}
            class={`h-8 w-full min-w-0 flex-row items-center gap-2 px-2 hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")} ${animated() ? "transition-colors" : ""} ${active() ? "bg-primary/10" : ""}`}
          >
            <View class={`h-4 w-[2px] shrink-0 rounded-full ${active() ? "bg-primary" : "bg-transparent"}`} />
            <Icon name={ICON[section.id]} size={GLYPH_SIZE.nav} tone={active() ? "primary" : TONE[section.id] ?? "neutral"} />
            <Text class={`min-w-0 flex-1 truncate text-sm ${active() ? "font-medium text-primary" : "text-muted-foreground"}`}>
              {sectionLabel(section.id)}
            </Text>
          </Button>
        );
      })}
    </Scroll>
  );
}

/**
 * Narrow Settings nav (`centerWidth < HEADER_STACK_BELOW`): native `Select` synced with
 * `SETTINGS_TOP_SECTIONS` and `settingsRoute`, keeping all 17 destinations accessible.
 */
function SectionPicker() {
  const items = (): { value: string; title: string; group: string }[] =>
    SETTINGS_TOP_SECTIONS.flatMap((section) =>
      section.tabs.map((id) => ({ value: id, title: sectionLabel(id), group: sectionLabel(section.id) })));
  const chosen = (): string => items().find((item) => item.value === settingsSection())?.title ?? t("nav.settings");
  return (
    <View class="gap-1">
      <Text class="text-xs font-medium text-muted-foreground">{t("nav.settings")}</Text>
      <Select
        accessibilityLabel={t("nav.settings")}
        value={settingsSection()}
        items={items()}
        onChange={(event) => {
          if (event.value !== null) settingsSection.set(event.value);
        }}
        popupClass={PICKER_POPUP()}
        itemClass={PICKER_ITEM()}
        groupClass="px-2.5 pt-2 pb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground"
        trigger={<SelectTrigger compact textClass="text-sm" value={chosen()} />}
      />
    </View>
  );
}

function SectionTabs() {
  const route = () => settingsRoute(settingsSection());
  return (
    <>
      {route().tabs.length > 1 ? (
        <Tabs
          orientation="horizontal"
          accessibilityLabel="settings-subtabs"
          indicatorClass="bottom-0 h-[2px] rounded-full bg-primary"
          class="flex-row flex-wrap items-center gap-1 border-b border-border/70 pb-1"
        >
          {route().tabs.map((tabId) => {
            const selected = (): boolean => route().sub === tabId;
            return (
              <Tab
                accessibilityLabel={tabId === route().top ? `settings-tab-${tabId}` : sectionLabel(tabId)}
                selected={selected()}
                onPress={() => settingsSection.set(tabId)}
                class={`h-8 min-h-0 shrink-0 flex-row items-center gap-1.5 px-3 text-xs font-medium hover:bg-accent/70 active:bg-accent ${FOCUS} ${DISABLED} ${round("control")} ${selected() ? "text-foreground" : "text-muted-foreground"}`}
              >
                <Icon name={ICON[tabId]} size={GLYPH_SIZE.section} tone={selected() ? "primary" : "neutral"} />
                <Text class={selected() ? "whitespace-nowrap text-xs font-medium text-foreground" : "whitespace-nowrap text-xs font-medium text-muted-foreground"}>
                  {sectionLabel(tabId)}
                </Text>
              </Tab>
            );
          })}
        </Tabs>
      ) : null}
    </>
  );
}

function Error() {
  return (
    <>
      {settingsError() === null ? null : (
        <TonePanel tone="destructive" icon="TriangleAlert" label="settings-error">
          <Text class="text-sm text-foreground">
            {`${t("notes.error")}: ${settingsError()?.message ?? ""}`}
          </Text>
        </TonePanel>
      )}
    </>
  );
}

export function Settings() {
  const is = (id: string) => settingsSection() === id;
  const widePage = (): boolean => is("projects") || is("sessions") || is("usage");
  // The header/tabs and the scrolling cards share one measured column: full width of the pane at
  // medium windows, centered at max-w-* when the pane has room, with the same edge alignment.
  const measureClass = (): string => (widePage() ? "mx-auto w-full min-w-0 max-w-6xl" : "mx-auto w-full min-w-0 max-w-5xl");
  return (
    <View class="min-h-0 min-w-0 flex-1 flex-row overflow-hidden rounded-(--radius) border border-border/70 bg-card/40" accessibilityLabel="settings-shell">
      {navAsPicker() ? null : <Nav />}
      <View class="min-h-0 min-w-0 flex-1 flex-col gap-5 px-6 py-5">
        <View class={`${measureClass()} shrink-0 gap-3.5 pe-2`}>
          <SettingsHeader />
          {navAsPicker() ? <SectionPicker /> : null}
          <SectionTabs />
          <Error />
        </View>
        {is("models") ? (
          <View class={`min-h-0 min-w-0 flex-1 ${measureClass()}`}>
            <Models />
          </View>
        ) : (
          <Scroll class="min-h-0 min-w-0 flex-1" contentClass={`${measureClass()} gap-5 pe-2 pb-8`} accessibilityLabel="settings-pane">
            {is("general") ? <General /> : null}
            {is("appearance") ? <Appearance /> : null}
            {is("chat") ? <Chat /> : null}
            {is("notifications") ? <Notifications /> : null}
            {is("shortcuts") ? <Shortcuts /> : null}
            {is("usage") ? <Usage /> : null}
            {is("about") || is("debug") ? <About initialDiagnosticsOpen={is("debug")} /> : null}
            {is("projects") ? <WorkspaceProjects /> : null}
            {is("sessions") ? <WorkspaceSessions /> : null}
            {is("motores") ? <Motores /> : null}
            {is("specialist") ? <Specialist /> : null}
            {is("builder") ? <Builder /> : null}
            {is("integrations") ? <Integrations /> : null}
            {is("assets") ? <Assets /> : null}
            {is("plugins") ? <Plugins /> : null}
          </Scroll>
        )}
      </View>
    </View>
  );
}
