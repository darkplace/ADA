// General and Appearance: the data this build reads, the window preferences, and the look of the app.
// The General page is the legacy `GeneralOptions.tsx` GeneralSection plus its DataSection: the four
// figures, the Window card and the Data card, in that order.
import { Scroll, Text, View, host, signal } from "nsh";
import { Button, ColorSwatch, HoverCard } from "nsh/base";
import { failureFor, openPath } from "../../fsopen";
import { clearSettingsExport, settingsExportError } from "../../settings-export";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { saveSettings, settingNum, settingStr, settingsError, snapshot, t } from "../../store";
import { ActionButton, DISABLED, FOCUS, HintBox, round } from "../../ui/kit";
import { TERMINAL_FONTS, UI_FONTS, terminalStack, uiStack } from "../../ui/fonts";
import { SliderField } from "../../ui/inputs";
import { Badge, CollapsibleSection, ErrorBanner, Row, SectionCard, Stat, SummaryLine } from "../../ui/surfaces";
import { ConfirmDialog } from "../../ui/overlays";
import { SettingSelect, SettingSwitch } from "./controls";

const label = (key: string, fallback: string): string => {
  const text = t(key);
  return text === key ? fallback : text;
};

const themeLabel = (): string =>
  snapshot().settingsChoices.themes.find((theme) => theme.id === settingStr("theme"))?.label ?? settingStr("theme");

const languageLabel = (): string =>
  settingStr("language") === "system"
    ? t("settings.systemDefault")
    : (snapshot().settingsChoices.languages.find((language) => language.code === settingStr("language"))?.label ?? settingStr("language"));

/**
 * The legacy DataSection: where the database lives and the settings document itself, exported to a
 * file the shell's save dialog picks, imported from a file the shell picks and reset to its
 * defaults. Export, import and reset are the shell's writes (`ada.settings.export`,
 * `ada.settings.import`, `ada.settings.reset`); the views only ask for them.
 */
function DataCard() {
  const failure = signal<string | null>(null);
  const confirming = signal(false);

  const reason = (error: unknown): string => (error instanceof Error ? error.message : String(error));

  const post = (action: string): void => {
    failure.set(null);
    // The legacy cleared the card's error when the button was pressed, before the shell answered.
    settingsError.set(null);
    try {
      host.post(action, {});
    } catch (error) {
      failure.set(reason(error));
    }
  };

  /** Exports through the shell's native save dialog; a retry clears the previous answer at once. */
  const exportSettings = (): void => {
    clearSettingsExport();
    post("ada.settings.export");
  };

  const resetSettings = (): void => {
    confirming.set(false);
    post("ada.settings.reset");
  };

  /** The card's file error: a post failure or the shell's literal export reason when `ok:false`. */
  const fileError = (): string | null => failure() ?? settingsExportError();

  return (
    <SectionCard
      title={t("settings.data")}
      icon="folder"
      action={
        snapshot().dataDir === "" ? undefined : (
          <HoverCard
            openDelay={450}
            closeDelay={200}
            placement="bottom"
            align="end"
            popupClass={`w-80 border border-border bg-popover p-3 shadow-md ${round("card")}`}
            trigger={
              <View
                focusable
                tooltip={<HintBox text={snapshot().dataDir} wide />}
                class={`flex-row items-center gap-1 px-1.5 py-0.5 hover:bg-accent/50 ${FOCUS} ${round("chip")}`}
                accessibilityLabel="general-data-info"
              >
                <Glyph name="Info" size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="max-w-36 truncate font-mono text-xs text-muted-foreground">{snapshot().dataDir}</Text>
              </View>
            }
          >
            <View class="gap-1.5">
              <SummaryLine label={t("settings.openDataFolder")} value={snapshot().dataDir} />
              <SummaryLine label={t("settings.version")} value={snapshot().appVersion === "" ? "—" : `v${snapshot().appVersion}`} />
            </View>
          </HoverCard>
        )
      }
    >
      <View class="flex-row flex-wrap items-center gap-2 px-5 py-3">
        <ActionButton
          small
          icon="FolderOpen"
          label={t("settings.openDataFolder")}
          accessibilityLabel={t("settings.openDataFolder")}
          disabled={snapshot().dataDir === ""}
          onPress={() => openPath("settings", snapshot().dataDir)}
        />
        <ActionButton
          small
          icon="Save"
          label={t("settings.exportSettings")}
          accessibilityLabel={t("settings.exportSettings")}
          onPress={exportSettings}
        />
        <ActionButton
          small
          icon="Download"
          label={t("settings.importSettings")}
          accessibilityLabel={t("settings.importSettings")}
          onPress={() => post("ada.settings.import")}
        />
        <ActionButton
          small
          destructive
          icon="RotateCcw"
          label={t("settings.resetSettings")}
          accessibilityLabel={t("settings.resetSettings")}
          onPress={() => confirming.set(true)}
        />
      </View>
      {fileError() === null ? null : (
        <View class="px-4 pb-3">
          <ErrorBanner label="data-file-error" text={fileError() ?? ""} compact />
        </View>
      )}
      {failureFor("settings") === null ? null : (
        <View class="px-4 pb-3">
          <ErrorBanner label="data-open-error" text={failureFor("settings") ?? ""} compact />
        </View>
      )}
      <ConfirmDialog
        open={confirming()}
        accessibilityLabel="reset-settings-dialog"
        title={t("settings.resetSettings")}
        icon="RotateCcw"
        message={t("settings.resetConfirm")}
        messageAccessibilityLabel="reset-settings-body"
        confirmLabel={t("settings.resetSettings")}
        confirmIcon="RotateCcw"
        confirmAccessibilityLabel="reset-settings-confirm"
        cancelAccessibilityLabel="reset-settings-cancel"
        destructive
        activeWhen={() => confirming()}
        onConfirm={resetSettings}
        onCancel={() => confirming.set(false)}
      />
    </SectionCard>
  );
}

export function General() {
  const s = () => snapshot();
  return (
    <View class="gap-4" accessibilityLabel="section-general">
      <View class="flex-row flex-wrap gap-2">
        <Stat measure="general:version" label={t("settings.version")} value={s().appVersion === "" ? "—" : `v${s().appVersion}`} />
        <Stat measure="general:theme" label={t("settings.theme")} value={themeLabel()} />
        <Stat measure="general:language" label={t("settings.language")} value={languageLabel()} />
        <Stat measure="general:channel" label={t("settings.updateChannel")} value={t("settings.update.beta")} />
      </View>
      <SectionCard title={t("settings.window")} icon="settings">
        <SettingSwitch field="startMaximized" label={t("settings.startMaximized")} help={t("ux.hint.startMaximized")} />
        <SettingSwitch field="closeToTray" label={t("settings.closeToTray")} help={t("settings.closeToTray.info")} />
      </SectionCard>
      <DataCard />
    </View>
  );
}

export function Appearance() {
  const choices = () => snapshot().settingsChoices;
  const activeTheme = () => choices().themes.find((theme) => theme.id === settingStr("theme")) ?? choices().themes[0];
  const fontSizes = () =>
    choices().uiFontSizes.map((size) => ({
      value: String(size),
      label: t(size === 14 ? "apCompact" : size === 18 ? "apLarge" : "apNormal"),
    }));
  const uiFonts = (): string[] => (choices().uiFonts ?? []).length > 0 ? choices().uiFonts : [...UI_FONTS];
  const terminalFonts = (): string[] => (choices().terminalFonts ?? []).length > 0 ? choices().terminalFonts : [...TERMINAL_FONTS];
  const uiFontLabel = (font: string): string =>
    font === "meslo"
      ? "MesloLGS NF"
      : label(font === "system" ? "uiFontSystem" : font === "inter" ? "uiFontInter" : font === "geist" ? "uiFontGeist" : font, font);
  const terminalFontLabel = (font: string): string =>
    font === "meslo"
      ? "MesloLGS NF"
      : font === "system"
        ? label("uiFontSystem", "System")
        : label(`mono${font[0]?.toUpperCase() ?? ""}${font.slice(1)}`, font);
  return (
    <View class="gap-4" accessibilityLabel="section-appearance">
      <SectionCard title={t("settings.appearance")} icon="palette">
        <View class="gap-2.5 border-b border-border/50 px-5 py-3.5">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="min-w-0 shrink text-sm text-foreground">{t("settings.theme")}</Text>
            {activeTheme() ? (
              <View class="min-w-0 flex-row flex-wrap items-center justify-end gap-1.5">
                {activeTheme()!.swatch.slice(0, 4).map((hex) => (
                  <ColorSwatch
                    color={hex}
                    accessibilityLabel={`theme-palette-${hex}`}
                    class={`size-4 border border-border/70 ${round("chip")}`}
                  />
                ))}
                <Text class="ps-1 text-xs text-muted-foreground">{activeTheme()!.label}</Text>
              </View>
            ) : null}
          </View>
          <View class="flex-row flex-wrap gap-2">
            {choices().themes.map((theme) => (
              <Button
                accessibilityLabel={`theme ${theme.id}`}
                selected={settingStr("theme") === theme.id}
                onPress={() => saveSettings({ theme: theme.id })}
                class={`w-52 max-w-full min-w-0 flex-row items-center gap-2.5 border border-border/80 bg-background/40 px-2.5 py-2 hover:bg-accent selected:border-primary selected:bg-primary/10 ${round("control")} ${FOCUS} ${DISABLED}`}
              >
                <View class={`h-7 w-12 shrink-0 flex-row items-center gap-0.5 overflow-hidden border border-border/80 bg-background/60 p-0.5 ${round("chip")}`} style={{ pointerEvents: "none" }}>
                  {theme.swatch.slice(0, 4).map((hex) => (
                    <ColorSwatch color={hex} class={`h-full flex-1 ${round("chip")}`} />
                  ))}
                </View>
                <Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">{theme.label}</Text>
              </Button>
            ))}
          </View>
        </View>
        <SettingSelect
          field="language"
          label={t("settings.language")}
          help={t("ux.hint.language")}
          searchable={false}
          options={[{ value: "system", label: t("settings.systemDefault") }, ...choices().languages.map((language) => ({ value: language.code, label: language.label }))]}
        />
        <SettingSelect field="uiFontSize" label={t("settings.uiFontSize")} help={t("ux.hint.uiFontSize")} numeric options={fontSizes()} />
        <SettingSelect
          field="uiFont"
          label={t("settings.uiFont")}
          help={t("settings.help.uiFont")}
          searchable
          options={uiFonts().map((font) => ({ value: font, label: uiFontLabel(font) }))}
        />
        <View class="border-b border-border/50 px-5 pb-3" accessibilityLabel="ui-font-preview">
          <View class={`min-w-0 border border-border/80 bg-background p-3 ${round("card")}`}>
            <Text class="text-sm leading-relaxed text-foreground" style={{ fontFamily: uiStack() }} accessibilityLabel="ui-font-preview-text">
              {t("settings.preview.sample")}
            </Text>
          </View>
        </View>
        <SettingSelect
          field="terminalFont"
          label={t("settings.terminalFont")}
          help={t("settings.help.terminalFont")}
          searchable
          options={terminalFonts().map((font) => ({ value: font, label: terminalFontLabel(font) }))}
        />
        <View class="border-b border-border/50 px-5 pb-3" accessibilityLabel="terminal-font-preview">
          <View class={`min-w-0 border border-border/80 bg-background p-3 ${round("card")}`}>
            <Scroll horizontal class="min-w-0" contentClass="gap-0" accessibilityLabel="terminal-font-preview-scroll">
              <Text
                class="whitespace-nowrap font-mono text-xs leading-relaxed text-foreground"
                style={{ fontFamily: terminalStack() }}
                accessibilityLabel="terminal-font-preview-text"
              >{`const preview = "ADA"\nconsole.log(preview)`}</Text>
            </Scroll>
          </View>
        </View>
        <SettingSelect
          field="density"
          label={t("settings.density")}
          help={t("settings.help.density")}
          options={choices().densities.map((density) => ({ value: density, label: t(density === "compact" ? "densityCompact" : "densityComfortable") }))}
        />
        <Row label={t("settings.cornerRadius")} help={t("settings.cornerRadiusHint")}>
          <View class="w-64 max-w-full min-w-0 flex-row items-center gap-2">
            <View class="min-w-0 flex-1">
              <SliderField
                inline
                accessibilityLabel={t("settings.cornerRadius")}
                min={choices().cornerRadius.min}
                max={choices().cornerRadius.max}
                step={1}
                value={settingNum("cornerRadius")}
                formatValue={(value) => `${value}px`}
                onChange={(value) => {
                  if (value !== settingNum("cornerRadius")) saveSettings({ cornerRadius: value });
                }}
              />
            </View>
            <ActionButton
              small
              label={t("common.default", "inherit")}
              accessibilityLabel={`${t("settings.cornerRadius")} ${t("common.default", "inherit")}`}
              onPress={() => saveSettings({ cornerRadius: choices().cornerRadius.default })}
            />
          </View>
        </Row>
        <SettingSwitch field="uiAnimations" label={t("settings.uiAnimations")} help={t("settings.help.uiAnimations")} />
        <SettingSwitch field="alwaysShowScrollbars" label={t("settings.alwaysScrollbars")} help={t("settings.help.alwaysScrollbars")} />
      </SectionCard>
      <CollapsibleSection
        title={t("settings.preview", "appearance")}
        icon="info"
        label="appearance-preview"
        triggerLabel="appearance-preview-toggle"
        defaultOpen
        contentClass="border-t border-border/60 p-4"
      >
        <View class="flex-row flex-wrap gap-3">
          {/* The interface card: the chosen density around a real button and badge. */}
          <View class={`min-w-56 max-w-full min-w-0 flex-1 gap-2 border border-border/80 bg-background p-3 ${round("card")}`} accessibilityLabel="preview-ui">
            <Text class="text-xs font-semibold tracking-wider uppercase text-muted-foreground">{t("settings.chat.tab.interface")}</Text>
            <Text class="text-sm leading-relaxed text-foreground" style={{ fontFamily: uiStack() }}>{t("settings.preview.sample")}</Text>
            <View class="mt-auto flex-row flex-wrap items-center gap-2 pt-3">
              <View class={`h-8 flex-row items-center bg-primary px-3 ${round("control")}`}>
                <Text class="text-xs font-medium text-primary-foreground">{t("settings.preview.action")}</Text>
              </View>
              <Badge text={t("common.ready")} tone="info" label="preview-badge" />
              <Text class="ms-auto text-xs text-muted-foreground">
                {t(settingStr("density") === "compact" ? "densityCompact" : "densityComfortable")}
              </Text>
            </View>
          </View>
          {/* The monospace card: the code in the chosen family, at the chosen interface size. */}
          <View class={`min-w-56 max-w-full min-w-0 flex-1 gap-2 border border-border/80 bg-background p-3 ${round("card")}`} accessibilityLabel="preview-mono-card">
            <Text class="text-xs font-semibold tracking-wider uppercase text-muted-foreground">{t("settings.preview.mono")}</Text>
            <Scroll horizontal class="min-w-0" contentClass="gap-0" accessibilityLabel="preview-mono-scroll">
              <Text
                class="whitespace-nowrap font-mono text-xs leading-relaxed text-foreground"
                style={{ fontFamily: terminalStack() }}
                accessibilityLabel="mono-preview"
              >{`const preview = "ADA"\nconsole.log(preview)`}</Text>
            </Scroll>
            <View class="mt-auto flex-row flex-wrap items-center gap-2 pt-3">
              <View class="flex-row items-center gap-1">
                <Glyph name="Type" size={12} tone="neutral" />
                <Text class="text-xs text-muted-foreground">{`${settingNum("uiFontSize")}px`}</Text>
              </View>
              <Text class="text-xs text-muted-foreground">·</Text>
              <Text class="text-xs text-muted-foreground">
                {terminalFontLabel(settingStr("terminalFont") || "system")}
              </Text>
            </View>
          </View>
        </View>
      </CollapsibleSection>
    </View>
  );
}
