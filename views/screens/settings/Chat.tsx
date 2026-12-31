// Chat: the composer's and the conversation's preferences, in the legacy tabs. They are stored in
// the settings document; the chat screen that reads them is a later phase, and the page says so.
import { Text, View } from "nsh";
import { chatAdvancedOpen, saveSettings, settingBool, settingStr, snapshot, t } from "../../store";
import { SettingNumber, SettingPicker, SettingSelect, SettingSwitch } from "./controls";
import { SearchableSelect, modelOptions } from "../../ui/inputs";
import { PermissionPicker } from "../../ui/permission-picker";
import { IconButton } from "../../ui/kit";
import { CollapsibleSection, ErrorBanner, Row, SectionCard } from "../../ui/surfaces";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap } from "../../wave4";

export function Chat() {
  const choices = () => snapshot().settingsChoices;
  const experienceOn = () => settingBool("experienceOptIn");
  const sandboxes = (): string[] => choices().codeSandboxes.filter((value) => value !== "container" && value !== "microvm");
  const smallProvider = (): string => settingStr("smallModelProvider");
  const smallProviderEntry = () => snapshot().providers.find((p) => p.id === smallProvider()) ?? null;
  const smallCatalog = (): string[] =>
    smallProvider() === ""
      ? []
      : [...(smallProviderEntry()?.models ?? []), ...(providerModelsMap()[smallProvider()] ?? [])];
  const smallModelChoices = () => [
    ...(smallProvider() === "" ? [] : [{ value: "", label: t("usage.quotaAuto") }]),
    ...modelOptions([smallCatalog()], settingStr("smallModel")),
  ];
  const smallBusy = (): boolean => smallProvider() !== "" && providerModelsBusy()[smallProvider()] === true;
  const smallError = (): string | null => (smallProvider() === "" ? null : (providerModelsError()[smallProvider()] ?? null));
  const detectSmallModels = (): void => {
    const provider = smallProvider();
    if (provider === "" || providerModelsBusy()[provider] === true) return;
    fetchProviderModels(provider);
  };
  return (
    <View class="gap-4" accessibilityLabel="section-chat">
      <SectionCard title={t("settings.chat.tab.behavior")} icon="shield">
        <Row label={t("settings.permissionDefaultMode")} help={t("settings.help.permissionDefaultMode")}>
          <PermissionPicker
            value={() => settingStr("permissionDefaultMode")}
            onChange={(mode, confirmed) => {
              if (mode === "auto" && !confirmed) return;
              saveSettings({ permissionDefaultMode: mode });
            }}
            placement="bottom"
            align="end"
          />
        </Row>
        <SettingSwitch field="freeModeEnabled" label={t("settings.freeMode")} help={t("settings.help.freeMode")} />
        <SettingSwitch field="goalAutoContinue" label={t("settings.goalAutoContinue")} help={t("settings.help.goalAutoContinue")} />
        <SettingSelect
          field="followUpBehavior"
          label={t("settings.followUp")}
          help={t("settings.help.followUp")}
          options={choices().followUps.map((value) => ({ value, label: t(value === "queue" ? "followQueue" : "followSteer") }))}
        />
      </SectionCard>
      <SectionCard title={t("settings.chat.tab.interface")} icon="message">
        <SettingSwitch field="enterToSend" label={t("settings.enterToSend")} help={t("settings.help.enterToSend")} />
        <SettingSwitch field="showReasoning" label={t("settings.showReasoning")} help={t("settings.help.showReasoning")} />
        <SettingSwitch field="autoFollowStreaming" label={t("settings.autoFollow")} help={t("settings.help.autoFollow")} />
        <SettingSwitch field="wideChat" label={t("settings.wideChat")} help={t("settings.help.wideChat")} />
        <SettingSwitch field="showTimestamps" label={t("settings.showTimestamps")} help={t("settings.help.showTimestamps")} />
      </SectionCard>
      <CollapsibleSection
        title={t("asset.advanced")}
        icon="Settings2"
        label="chat-advanced"
        triggerLabel="chat-advanced-toggle"
        open={chatAdvancedOpen()}
        onOpenChange={(open) => chatAdvancedOpen.set(open)}
        contentClass="border-t border-border/60 p-0"
      >
        <SettingNumber field="goalMaxTurns" label={t("settings.goalMaxTurns")} help={t("settings.help.goalMaxTurns")} />
        <SettingNumber field="maxToolIterations" label={t("settings.maxToolIterations")} help={t("settings.help.maxToolIterations")} />
        <SettingNumber field="approvalTimeoutMinutes" label={t("settings.approvalTimeout")} help={t("settings.help.approvalTimeout")} />
        <SettingNumber field="questionTimeoutMinutes" label={t("settings.questionTimeout")} help={t("settings.help.questionTimeout")} />
        <SettingSwitch field="largePasteAsFile" label={t("settings.largePaste")} help={t("settings.help.largePaste")} />
        <SettingSwitch field="collapseLongUserMessages" label={t("settings.collapseLong")} help={t("settings.help.collapseLong")} />
        <SettingSwitch field="wrapCodeLines" label={t("settings.wrapCode")} help={t("settings.help.wrapCode")} />
        <SettingSwitch field="spellCheck" label={t("settings.spellCheck")} help={t("settings.help.spellCheck")} />
        <SettingSwitch field="codeMode" label={t("settings.codeMode")} help={t("settings.help.codeMode")} />
        {sandboxes().length > 0 ? (
          <SettingSelect
            field="codeSandbox"
            label={t("settings.codeSandbox")}
            options={sandboxes().map((value) => ({ value, label: value }))}
          />
        ) : (
          <Row label={t("settings.codeSandbox")}>
            <Text class="text-sm text-muted-foreground" accessibilityLabel="code-sandbox-unavailable">
              {t("builder.settings.unavailable")}
            </Text>
          </Row>
        )}
        <SettingSwitch field="delegationsOpen" label={t("settings.delegationsOpen")} help={t("settings.help.delegationsOpen")} />
        <SettingSwitch field="interactiveReplies" label={t("settings.interactiveReplies")} help={t("settings.help.interactiveReplies")} />
        <SettingSwitch field="experienceOptIn" label={t("settings.experienceOptIn")} help={t("settings.help.experienceOptIn")} />
        <Row label={t("settings.smallModel", "chatSettings")} help={t("settings.help.smallModel", "chatSettings")} stacked>
          <View class="w-full min-w-0 gap-2">
            <SettingPicker
              field="smallModelProvider"
              label={t("settings.smallModel", "chatSettings")}
              wide
              searchable
              options={[{ value: "", label: t("settings.smallModelTask") }, ...snapshot().providers.map((p) => ({ value: p.id, label: p.label }))]}
            />
            <View class="min-w-0 w-64 max-w-full flex-row items-center gap-1.5">
              <View class="min-w-0 flex-1">
                <SearchableSelect
                  compact
                  openKey="chat-small-model"
                  label={t("settings.model")}
                  value={settingStr("smallModel")}
                  options={smallModelChoices()}
                  placeholder={smallProvider() === "" ? t("settings.smallModelTask") : t("usage.quotaAuto")}
                  disabled={smallProvider() === ""}
                  onChange={(next) => saveSettings({ smallModel: next })}
                />
              </View>
              <IconButton
                icon="RefreshCw"
                label="small-model-load-models"
                hint={t("providers.loadModels")}
                disabled={smallProvider() === "" || smallBusy()}
                onPress={detectSmallModels}
                boxClass="size-8"
              />
            </View>
            {smallBusy() ? (
              <Text class="text-xs text-muted-foreground" accessibilityLabel="small-model-busy">
                {t("integrations.local.working")}
              </Text>
            ) : null}
            {smallError() === null ? null : <ErrorBanner text={smallError()!} compact label="small-model-error" />}
          </View>
        </Row>
        <SettingSwitch field="autoRecap" label={t("settings.autoRecap")} help={t("settings.help.autoRecap")} disabled={!experienceOn()} />
      </CollapsibleSection>
    </View>
  );
}
