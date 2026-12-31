import { signal, Text, View } from "nsh";
import { ChipGroup, ReadOnlyBlock, SearchableSelect, SwitchField, TextField, modelOptions } from "../ui/inputs";
import { FormActions, IconButton } from "../ui/kit";
import { CredentialBadges, CredentialRejectionPanel } from "../ui/credential";
import { appKind, kindLabel } from "../pipeline";
import { ErrorBanner, Fact, FormError } from "../ui/surfaces";
import { TargetEditor } from "./TargetEditor";
import {
  closeForm,
  pairForDisplay,
  projectDraft,
  selectedProject,
  setProjectField,
  snapshot,
  submitForm,
  t,
} from "../store";
import {
  fetchProviderModels,
  providerModelsBusy,
  providerModelsError,
  providerModelsMap,
} from "../wave4";
import type { ChainTarget, Provider } from "../types";

// Signals are read inside the JSX only: a component body runs once, the JSX expressions re-run.
const d = projectDraft;
const choices = () => snapshot().choices;
const isDefaultSpecialist = (runtime: string): boolean => runtime === "" || runtime === "default";
const HTTP_URL = /^https?:\/\/\S+$/i;

/** The endpoint the unified model detector uses for `local`, exactly as Providers does. */
function localEndpoint(): string {
  const settings = snapshot().settings;
  const stored = settings !== null && typeof settings === "object" ? (settings as Record<string, unknown>) : {};
  const fromLocal = typeof stored["localEndpoint"] === "string" ? (stored["localEndpoint"] as string).trim() : "";
  if (fromLocal !== "") return fromLocal;
  const baseUrls = stored["baseUrls"];
  const saved =
    baseUrls !== null && typeof baseUrls === "object" && !Array.isArray(baseUrls)
      ? (baseUrls as Record<string, unknown>)["local"]
      : undefined;
  const fromBaseUrls = typeof saved === "string" ? saved.trim() : "";
  if (fromBaseUrls !== "") return fromBaseUrls;
  return snapshot().providers.find((p) => p.id === "local")?.baseUrl.trim() ?? "";
}

/** Edit project: editable name, targetKind/targetPath, goal, TargetEditor chains and settings. */
export function ProjectForm() {
  const endpointError = signal<string | null>(null);
  const kind = () => appKind(selectedProject());
  const targetKinds = () => {
    const base = choices().targetKinds;
    return base.length > 0 ? base : ["folder", "file", "url", "none"];
  };
  const orchChoices = (): ChainTarget[] => {
    const chain = d().orchestratorChain ?? [];
    if (chain.length > 0) return chain;
    return [{ provider: d().provider, model: d().model, effort: d().orchestratorEffort ?? "default" }];
  };
  const draftProviderRow = (): Provider | null => {
    const first = orchChoices()[0];
    const id = (first?.provider ?? "").trim() || d().provider.trim() || snapshot().selectedProvider;
    return snapshot().providers.find((row) => row.id === id) ?? null;
  };
  const specChoices = (): ChainTarget[] => [
    isDefaultSpecialist(d().specialistRuntime)
      ? { runtime: "default", model: "", effort: d().specialistEffort, engine: "cli" }
      : { runtime: d().specialistRuntime, model: d().specialistModel, effort: d().specialistEffort, engine: "cli" },
  ];

  const onOrchChange = (next: ChainTarget[]) => {
    const first = next[0];
    const provider = first?.provider ? first.provider : d().provider;
    projectDraft.set({
      ...d(),
      orchestratorChain: next,
      ...(first?.provider ? { provider: first.provider } : {}),
      ...(first?.model !== undefined ? { model: pairForDisplay(provider, first.model).model } : {}),
      ...(first?.effort ? { orchestratorEffort: first.effort } : {}),
    });
  };
  const onSpecChange = (next: ChainTarget[]) => {
    const first = next[0];
    if (!first) return;
    const nextRuntime = isDefaultSpecialist(first.runtime ?? "") ? "default" : (first.runtime ?? d().specialistRuntime);
    projectDraft.set({
      ...d(),
      specialistRuntime: nextRuntime,
      specialistModel: nextRuntime === "default" ? "" : first.model,
      specialistEffort: nextRuntime === "default" ? "default" : (first.effort ?? d().specialistEffort),
    });
  };
  const localCatalog = (): string[] => [
    ...(providerModelsMap()["local"] ?? []),
    ...(snapshot().providers.find((p) => p.id === "local")?.models ?? []),
  ];
  const localDetectBusy = (): boolean => providerModelsBusy()["local"] === true;
  const localDetectError = (): string | null => {
    const local = endpointError();
    if (local !== null) return local;
    const error = providerModelsError()["local"] ?? null;
    if (error === null) return null;
    const mentionsKey = ["key", "clave", "llave", "schlüssel", "chave", "chiave", "ключ", "مفتاح", "キー", "키", "密钥", "鍵", "कुंजी"].some((word) =>
      error.toLowerCase().includes(word),
    );
    return /\b40[13]\b/.test(error) && !mentionsKey
      ? `${error} · ${t("providers.configure")} ${t("providers.apiKey")}`
      : error;
  };
  const detectLocalModels = (): void => {
    if (localDetectBusy()) return;
    const endpoint = localEndpoint();
    if (endpoint === "") {
      endpointError.set(t("providers.endpointMissing"));
      return;
    }
    if (!HTTP_URL.test(endpoint)) {
      endpointError.set(t("integrations.local.problem.endpoint"));
      return;
    }
    endpointError.set(null);
    fetchProviderModels("local", endpoint);
  };

  return (
    <View class="gap-3" accessibilityLabel="project-edit-form">
      <Text class="text-lg text-foreground">{t("nav.settings")}</Text>
      <FormError />
      <TextField
        field="name"
        autoFocus
        label={t("np.name")}
        value={d().name}
        maxLength={choices().limits.name}
        onChange={(v) => setProjectField("name", v)}
      />
      {kind() !== null ? null : (
        <View class="gap-3">
          <ChipGroup
            field="targetKind"
            label={t("np.summary.target", "projectSummary")}
            value={d().targetKind}
            options={targetKinds()}
            onChange={(v) => setProjectField("targetKind", v)}
          />
          {d().targetKind === "none" ? null : (
            <TextField
              field="targetPath"
              label={t("builder.target")}
              value={d().targetPath}
              onChange={(v) => setProjectField("targetPath", v)}
            />
          )}
          <ChipGroup
            field="goal"
            label={t("settings.goal")}
            value={d().goal}
            options={choices().goals}
            onChange={(v) => setProjectField("goal", v)}
          />
        </View>
      )}
      <TargetEditor
        role="orchestrator"
        choices={orchChoices()}
        mode={d().orchestratorRotate === true ? "rotate" : "fixed"}
        defaultCli={d().specialistRuntime}
        defaultEffort={d().orchestratorEffort ?? "default"}
        onChange={onOrchChange}
        onModeChange={(mode) => setProjectField("orchestratorRotate", mode === "rotate")}
      />
      {draftProviderRow() === null || (draftProviderRow()!.credentialSource === undefined && draftProviderRow()!.credentialState === undefined) ? null : (
        <View class="gap-1">
          <CredentialBadges provider={() => draftProviderRow()!} labelPrefix="project credential" />
          <CredentialRejectionPanel provider={() => draftProviderRow()!} label="project-credential-rejected" />
        </View>
      )}
      <TargetEditor
        role="specialist"
        choices={specChoices()}
        mode={d().specialistRotate ? "rotate" : "fixed"}
        defaultCli={d().specialistRuntime}
        defaultEffort={d().specialistEffort}
        onChange={onSpecChange}
        onModeChange={(mode) => setProjectField("specialistRotate", mode === "rotate")}
      />
      <View class="gap-1">
        <Text class="text-xs text-muted-foreground">{t("project.localModel")}</Text>
        <View class="min-w-0 flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <SearchableSelect
              openKey="project-local-model"
              label={t("project.localModel")}
              value={d().localModel}
              options={modelOptions([localCatalog()], d().localModel)}
              placeholder={t("integrations.local.modelPlaceholder")}
              onChange={(value) => setProjectField("localModel", value)}
            />
          </View>
          <IconButton
            icon="RefreshCw"
            label="project-load-local-models"
            hint={t("providers.loadModels")}
            disabled={localDetectBusy()}
            onPress={detectLocalModels}
            boxClass="size-9"
          />
        </View>
        {localDetectBusy() ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel="project-models-busy">
            {t("integrations.local.working")}
          </Text>
        ) : null}
        {localDetectError() === null ? null : <ErrorBanner compact label="project-models-error" text={localDetectError()!} />}
      </View>
      <TextField
        field="starterRequest"
        label={t("project.requestPlaceholder")}
        value={d().starterRequest}
        multiline
        maxLength={choices().limits.text}
        onChange={(v) => setProjectField("starterRequest", v)}
      />
      {kind() !== null ? null : (
        <SwitchField
          field="privateUseAcknowledged"
          label={t("project.privateUse")}
          checked={d().privateUseAcknowledged}
          onChange={(v) => setProjectField("privateUseAcknowledged", v)}
        />
      )}
      {selectedProject() !== null ? (
        <ReadOnlyBlock>
          {kind() !== null ? (
            <Fact layout="stacked" label={t("pipeline.projectType")} value={kindLabel(kind()!)} />
          ) : null}
          {kind() === null && (selectedProject()?.targetEngines?.length ?? 0) > 0 ? (
            <Fact layout="stacked" label={t("settings.group.engines")} value={selectedProject()?.targetEngines?.join(" · ") ?? ""} />
          ) : null}
          <Fact layout="stacked" label={t("panel.work")} value={selectedProject()?.folder ?? ""} />
          <Fact
            layout="stacked"
            label={t("settings.chain")}
            value={`${selectedProject()?.orchestratorChain} / ${selectedProject()?.specialistChain}`}
          />
          {kind() !== null ? (
            <Fact layout="stacked" label={t("builder.brief")} value={selectedProject()?.brief ?? ""} />
          ) : (
            <Fact layout="stacked" label={t("np.analysis.report")} value={selectedProject()?.hasAnalysis ? t("common.ready") : t("common.none")} />
          )}
        </ReadOnlyBlock>
      ) : null}
      <FormActions onSave={submitForm} onCancel={closeForm} />
    </View>
  );
}
