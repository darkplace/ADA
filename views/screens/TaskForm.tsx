import { Text, View } from "nsh";
import { ChipGroup, ReadOnlyBlock, SearchableSelect, SwitchField, TextField, modelOptions } from "../ui/inputs";
import { PermissionPicker } from "../ui/permission-picker";
import { FormActions, IconButton, InfoHint } from "../ui/kit";
import { ErrorBanner, Fact, FormError } from "../ui/surfaces";
import { availableProviderIds, closeForm, form, selectedTask, setTaskField, snapshot, submitForm, taskDraft, t } from "../store";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap } from "../wave4";

// Signals are read inside the JSX only: a component body runs once, the JSX expressions re-run.
const editing = () => {
  const open = form();
  return open?.kind === "task" && open.mode === "edit";
};
const d = taskDraft;
const choices = () => snapshot().choices;

/** New and edit task. Edit shows request, state, result and error read-only. */
export function TaskForm() {
  const provider = (): string => d().provider || snapshot().selectedProvider;
  const catalog = (): string[] => {
    const id = provider();
    if (id === "") return [];
    const p = snapshot().providers.find((row) => row.id === id);
    return [...(p?.models ?? []), ...(providerModelsMap()[id] ?? [])];
  };
  const modelChoices = () => [
    { value: "", label: t("common.default", "inherit") },
    ...modelOptions([catalog()], d().model),
  ];
  const modelsBusy = (): boolean => provider() !== "" && providerModelsBusy()[provider()] === true;
  const modelsError = (): string | null => (provider() === "" ? null : (providerModelsError()[provider()] ?? null));
  const detectModels = (): void => {
    const id = provider();
    if (id === "" || providerModelsBusy()[id] === true) return;
    fetchProviderModels(id);
  };
  return (
    <View class="gap-3" accessibilityLabel={editing() ? "task-edit-form" : "task-create-form"}>
      <Text class="text-lg text-foreground">{editing() ? t("task.rename") : t("project.newTask")}</Text>
      <FormError />
      <TextField
        field="title"
        autoFocus
        label={t("np.name")}
        value={d().title}
        maxLength={choices().limits.title}
        onChange={(v) => setTaskField("title", v)}
      />
      {editing() ? null : (
        <TextField
          field="request"
          label={t("chat.input")}
          value={d().request}
          multiline
          maxLength={choices().limits.text}
          onChange={(v) => setTaskField("request", v)}
        />
      )}
      <ChipGroup
        field="provider"
        label={t("settings.provider")}
        value={d().provider}
        options={availableProviderIds(d().provider)}
        clearLabel={t("common.default", "inherit")}
        onChange={(v) => setTaskField("provider", v)}
      />
      <View class="gap-1">
        <View class="flex-row items-center gap-1">
          <Text class="text-xs text-muted-foreground">{t("settings.model")}</Text>
          <InfoHint label={t("settings.model")} text={t("common.default", "inherit")} />
        </View>
        <View class="min-w-0 flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <SearchableSelect
              openKey="task-model"
              label={t("settings.model")}
              value={d().model}
              options={modelChoices()}
              placeholder={t("integrations.local.modelPlaceholder")}
              onChange={(v) => setTaskField("model", v)}
            />
          </View>
          <IconButton
            icon="RefreshCw"
            label="task-load-models"
            hint={t("providers.loadModels")}
            disabled={modelsBusy()}
            onPress={detectModels}
            boxClass="size-9"
          />
        </View>
        {modelsBusy() ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel="task-models-busy">
            {t("integrations.local.working")}
          </Text>
        ) : null}
        {modelsError() === null ? null : <ErrorBanner compact label="task-models-error" text={modelsError()!} />}
      </View>
      <View class="gap-1">
        <Text class="text-xs text-muted-foreground">{t("task.permissionMode")}</Text>
        <View class="items-start">
          <PermissionPicker
            value={() => d().permissionMode}
            onChange={(mode, confirmed) => {
              if (mode === "auto" && !confirmed) return;
              setTaskField("permissionMode", mode);
            }}
            placement="bottom"
            align="start"
          />
        </View>
      </View>
      <SwitchField field="inWork" label={t("task.inWork")} checked={d().inWork} onChange={(v) => setTaskField("inWork", v)} />
      <SwitchField field="pinned" label={t("task.pinned")} checked={d().pinned} onChange={(v) => setTaskField("pinned", v)} />
      <SwitchField field="archived" label={t("settings.archived")} checked={d().archived} onChange={(v) => setTaskField("archived", v)} />
      {editing() && selectedTask() !== null ? (
        <ReadOnlyBlock>
          <Fact layout="stacked" label={t("settings.state")} value={selectedTask()?.state ?? ""} />
          <Fact layout="stacked" label={t("chat.input")} value={selectedTask()?.request ?? ""} />
          <Fact layout="stacked" label={t("asset.result")} value={selectedTask()?.result ?? ""} />
          <Fact layout="stacked" label={t("tui.section.error")} value={selectedTask()?.error ?? ""} />
        </ReadOnlyBlock>
      ) : null}
      <FormActions onSave={submitForm} onCancel={closeForm} />
    </View>
  );
}
