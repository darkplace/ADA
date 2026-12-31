// Main model selection shared by Providers and Specialist: orchestrator and specialist model,
// independent of the provider catalog and driven only by the snapshot (models, contexts, efforts).
import { computed, effect, signal, Text, untracked, View, type JSX } from "nsh";
import { Select } from "nsh/base";
import { modelEffortsFor, modelOffered, pairForDisplay, pairModelValid, saveSettings, settingStr, snapshot, t } from "../../store";
import type { Provider } from "../../types";
import { chain, changeTarget, runtimeModels, saveChain } from "../../workspace";
import { SearchableSelect, SelectTrigger, isSelectOpen, modelOptions } from "../../ui/inputs";
import { EffortSelect, stableEffortLevels } from "../../ui/effort";
import { IconButton } from "../../ui/kit";
import { ErrorBanner, EmptyNote, Row, SectionCard } from "../../ui/surfaces";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap, refreshRuntimeHealth, runtimeHealthBusy, runtimeHealthError, runtimeHealthMap } from "../../wave4";
import { PICKER_ITEM, PICKER_POPUP } from "./controls";

const equalOptions = (a: { value: string; label: string }[], b: { value: string; label: string }[]): boolean =>
  a.length === b.length && a.every((item, index) => item.value === b[index]?.value && item.label === b[index]?.label);

const offeredModels = (provider: Provider | null, models: readonly string[] | undefined): string[] => {
  if (provider === null || models === undefined) return [];
  return models.filter((model) => modelOffered(provider, model));
};

/** A stable searchable model picker with its open state kept across snapshot refreshes. */
export function ModelSearchSelect(props: {
  id: string;
  value: string;
  options: readonly { value: string; title: string }[];
  placeholder: string;
  onChange: (value: string) => void;
  empty?: JSX.Element;
  onOpen?: () => void;
}) {
  return (
    <SearchableSelect
      compact
      openKey={props.id}
      label={props.id}
      value={props.value}
      options={props.options.map((option) => ({ value: option.value, label: option.title }))}
      placeholder={props.placeholder}
      empty={props.empty}
      onOpen={props.onOpen}
      onChange={props.onChange}
      class="w-full"
    />
  );
}

/** Orchestrator model: provider, model and the selected model's real reasoning levels. */
export function OrchestratorModelFields() {
  const savedProvider = (): string => settingStr("provider") || snapshot().selectedProvider;
  const savedModel = (): string => pairForDisplay(savedProvider(), settingStr("model") || snapshot().selectedModel).model;
  const chosenProvider = signal(savedProvider());
  const chosenModel = signal(savedModel());
  let lastSavedProvider = savedProvider();
  let lastSavedModel = savedModel();

  effect(() => {
    const provider = savedProvider();
    const model = savedModel();
    untracked(() => {
      if (provider === lastSavedProvider && model === lastSavedModel) return;
      lastSavedProvider = provider;
      lastSavedModel = model;
      chosenProvider.set(provider);
      chosenModel.set(model);
    });
  });

  const providerOptions = computed(
    () => snapshot().providers.map((p) => ({ value: p.id, label: p.label })),
    { equals: equalOptions },
  );
  const providerEntry = () => snapshot().providers.find((p) => p.id === chosenProvider()) ?? null;
  const providerCatalog = (): string[] => offeredModels(providerEntry(), providerEntry()?.models);
  const currentModel = (): string => pairForDisplay(chosenProvider(), chosenModel()).model;
  const modelChoices = computed(
    () =>
      modelOptions(
        [providerCatalog(), offeredModels(providerEntry(), providerModelsMap()[chosenProvider()])],
        currentModel() !== "" ? currentModel() : undefined,
      ),
    { equals: equalOptions },
  );
  const modelsBusy = (): boolean => providerModelsBusy()[chosenProvider()] === true;
  const modelsError = (): string | null => providerModelsError()[chosenProvider()] ?? null;
  const refreshProvider = (provider: string): void => {
    if (provider === "" || providerModelsBusy()[provider] === true) return;
    fetchProviderModels(provider);
  };
  const detectModels = (): void => refreshProvider(chosenProvider());
  const levels = stableEffortLevels(
    "orchestrator-effort",
    () => chosenProvider(),
    currentModel,
    () => modelEffortsFor(chosenProvider(), currentModel()),
    true,
  );

  const saveOrchestrator = (providerId: string, modelId: string, effort?: string): void => {
    const provider = providerId.trim();
    const model = modelId.trim();
    if (provider === "" || model === "") return;
    const rows = chain("orchestrator");
    const old = rows[0];
    const nextEffort = effort ?? old?.effort ?? settingStr("orchestratorEffort") ?? "default";
    const head = {
      provider,
      model,
      effort: nextEffort || "default",
      ...(old?.account && old.provider === provider ? { account: old.account } : {}),
    };
    saveChain("orchestrator", [head, ...rows.slice(1)]);
  };

  const pickProvider = (id: string): void => {
    // Changing provider clears the model draft: no defaultModel or first catalog entry is guessed.
    chosenProvider.set(id);
    chosenModel.set("");
    refreshProvider(id);
  };

  const pickModel = (model: string): void => {
    if (model !== "" && !pairModelValid(chosenProvider(), model)) return;
    chosenModel.set(model);
    saveOrchestrator(chosenProvider(), model);
    detectModels();
  };

  return (
    <View class="min-w-0" accessibilityLabel="orchestrator-model-fields">
      <Row label={t("settings.provider")}>
        <View class="w-64 max-w-full min-w-0">
          <SearchableSelect
            compact
            openKey="orchestrator-provider"
            label="orchestrator-provider"
            value={chosenProvider()}
            options={providerOptions()}
            placeholder={providerEntry()?.label ?? chosenProvider()}
            onOpen={detectModels}
            onChange={pickProvider}
          />
        </View>
      </Row>
      <Row label={t("settings.model")}>
        <View class="min-w-0 w-64 max-w-full gap-1">
          <View class="min-w-0 w-full flex-row items-center gap-1.5">
            <View class="min-w-0 flex-1">
              <SearchableSelect
                compact
                openKey="orchestrator-model"
                label="orchestrator-model"
                value={currentModel()}
                options={modelChoices()}
                placeholder={t("integrations.local.modelPlaceholder")}
                onOpen={detectModels}
                onChange={pickModel}
              />
            </View>
            <IconButton
              icon="RefreshCw"
              label="orchestrator-load-models"
              hint={t("providers.loadModels")}
              disabled={modelsBusy() || chosenProvider() === ""}
              onPress={detectModels}
              boxClass="size-8"
            />
          </View>
          {modelsBusy() ? (
            <Text class="text-xs text-muted-foreground" accessibilityLabel="orchestrator-models-busy">
              {t("integrations.local.working")}
            </Text>
          ) : null}
          {modelsError() === null ? null : <ErrorBanner text={modelsError()!} compact label="orchestrator-models-error" />}
        </View>
      </Row>
      {levels().length > 0 || isSelectOpen("orchestrator-effort") ? (
        <Row label={t("settings.effort")} help={t("ux.hint.effort")} stacked>
          <View class="min-w-0 w-64 max-w-full">
            <EffortSelect
              label="orchestrator-effort"
              value={settingStr("orchestratorEffort") || "default"}
              levels={levels()}
              includeDefault
              choiceLabel={(value) => `orchestrator-effort ${value}`}
              onChange={(effort) => saveOrchestrator(chosenProvider(), currentModel(), effort)}
              triggerClass="w-full"
            />
          </View>
        </Row>
      ) : null}
    </View>
  );
}

/** Specialist model: destination (Default, provider API or CLI runtime), model and real levels. */
export function SpecialistModelFields(props: {
  destinationLabel?: string;
  modelLabel?: string;
  effortField?: string;
}) {
  const destinationLabel = (): string => props.destinationLabel ?? "specialist-runtime";
  const modelLabel = (): string => props.modelLabel ?? "specialist-model";
  const effortField = (): string => props.effortField ?? "specialist-effort";
  const effortKey = effortField();
  const primary = () => chain("specialist")[0];
  const currentRuntime = (): string => primary()?.runtime ?? settingStr("specialistRuntime");
  const destination = (): string => {
    const p = primary();
    const runtime = p?.runtime ?? settingStr("specialistRuntime");
    if (p?.provider && p.engine === "api") return `api:${p.provider}`;
    if (runtime === "" || runtime === "default") return p?.provider ? `api:${p.provider}` : "default";
    return `cli:${runtime}`;
  };
  const runtimeChoices = (): { id: string; label: string }[] => {
    const runtimes = snapshot().workspaceChoices?.runtimes ?? [];
    if (runtimes.length > 0) return runtimes.map((r) => ({ id: r.id, label: r.label ?? r.id }));
    return snapshot().choices.specialistRuntimes.map((id) => ({ id, label: id }));
  };
  const providerDestinations = (): { value: string; label: string }[] => {
    const rows = snapshot().providers.map((p) => ({ value: `api:${p.id}`, label: p.label }));
    if (!rows.some((row) => row.value === "api:local")) rows.unshift({ value: "api:local", label: t("integrations.local.engine") });
    return rows;
  };
  const destinations = computed(
    () => [
      { value: "default", label: t("common.default") },
      ...providerDestinations(),
      ...runtimeChoices().map((r) => ({ value: `cli:${r.id}`, label: r.label })),
    ],
    { equals: equalOptions },
  );
  const destinationTitle = (): string => {
    const known = destinations().find((item) => item.value === destination())?.label;
    if (known !== undefined && known !== "") return known;
    if (destination() === "default") return t("common.default");
    return destination().replace(/^(api|cli):/, "") || t("common.default");
  };
  const currentProviderKey = (): string => {
    const dest = destination();
    if (dest.startsWith("api:")) return primary()?.provider ?? settingStr("provider");
    if (dest.startsWith("cli:")) return primary()?.runtime ?? settingStr("specialistRuntime");
    return "";
  };
  const catalog = (): string[] => {
    const dest = destination();
    if (dest === "default") return [];
    if (dest.startsWith("cli:")) {
      const runtime = currentRuntime();
      return [...runtimeModels(runtime), ...(runtimeHealthMap()[runtime]?.models ?? [])];
    }
    const provider = currentProviderKey();
    const row = snapshot().providers.find((p) => p.id === provider) ?? null;
    return [
      ...offeredModels(row, row?.models),
      ...offeredModels(row, providerModelsMap()[provider]),
    ];
  };
  const currentModel = (): string => {
    const dest = destination();
    if (dest === "default") return "";
    const raw = primary()?.model ?? settingStr("specialistModel");
    if (dest.startsWith("cli:")) return raw;
    return pairForDisplay(currentProviderKey(), raw).model;
  };
  const modelChoices = computed(
    () => modelOptions([catalog()], currentModel() !== "" ? currentModel() : undefined),
    { equals: equalOptions },
  );
  const catalogEmpty = (): boolean => destination().startsWith("cli:") && catalog().length === 0;
  const cliDetail = (): string => (runtimeHealthMap()[currentRuntime()]?.detail ?? "").trim();
  const modelsBusy = (): boolean => {
    const dest = destination();
    if (dest === "default") return false;
    return dest.startsWith("cli:")
      ? runtimeHealthBusy()[currentRuntime()] === true
      : providerModelsBusy()[currentProviderKey()] === true;
  };
  const modelsError = (): string | null => {
    const dest = destination();
    if (dest === "default") return null;
    return dest.startsWith("cli:")
      ? runtimeHealthError()
      : (providerModelsError()[currentProviderKey()] ?? null);
  };
  const detectModels = (): void => {
    const dest = destination();
    if (dest === "default") return;
    if (dest.startsWith("cli:")) {
      const runtime = currentRuntime();
      if (runtime === "" || runtime === "default" || runtimeHealthBusy()[runtime] === true) return;
      refreshRuntimeHealth(runtime);
      return;
    }
    const provider = currentProviderKey();
    if (provider === "" || providerModelsBusy()[provider] === true) return;
    fetchProviderModels(provider);
  };
  const inheritedOrchestrator = (): string => {
    const provider = settingStr("provider") || snapshot().selectedProvider;
    const model = settingStr("model") || snapshot().selectedModel;
    const pair = pairForDisplay(provider, model);
    if (pair.provider === "" && pair.model === "") return t("common.none");
    if (pair.provider === "") return pair.model;
    return `${pair.provider} · ${pair.model === "" ? t("common.none") : pair.model}`;
  };
  const effortProvider = (): string => (destination() === "default" ? "" : currentProviderKey());
  const effortModel = (): string => (destination() === "default" ? "" : currentModel());
  const levels = stableEffortLevels(
    effortKey,
    effortProvider,
    effortModel,
    () => modelEffortsFor(effortProvider(), effortModel()),
    true,
  );

  const setDestination = (value: string): void => {
    if (value === "default") {
      saveSettings({ specialistRuntime: "default", specialistModel: "", specialistChain: [] });
      return;
    }
    const [engine, dest] = value.split(":");
    const current = primary();
    if (!dest) return;
    if (engine === "cli") {
      if (dest === "default") return;
      // Changing destination clears the model: no runtime default or first model is guessed.
      changeTarget("specialist", 0, {
        runtime: dest,
        model: "",
        engine: "cli",
        ...(current?.effort ? { effort: current.effort } : {}),
      });
    } else {
      const runtime = [current?.runtime, settingStr("specialistRuntime"), ...snapshot().choices.specialistRuntimes].find(
        (id) => id !== undefined && id !== "" && id !== "default",
      ) ?? "claude";
      changeTarget("specialist", 0, {
        provider: dest,
        model: "",
        engine: "api",
        runtime,
        ...(current?.effort ? { effort: current.effort } : {}),
      });
    }
  };
  const setModel = (model: string): void => {
    if (!destination().startsWith("cli:") && model !== "" && !pairModelValid(currentProviderKey(), model)) return;
    changeTarget("specialist", 0, { ...primary(), model });
    if (!destination().startsWith("cli:")) detectModels();
  };
  const setEffort = (effort: string): void => {
    if (destination() === "default") return;
    const current = primary();
    if (current === undefined) {
      saveSettings({ specialistEffort: effort });
      return;
    }
    changeTarget("specialist", 0, { ...current, effort });
  };
  const effortValue = (): string => primary()?.effort ?? (settingStr("specialistEffort") || "default");
  const emptyState = (): JSX.Element => (
    <EmptyNote padded text={t("providers.noModels")} detail={destination().startsWith("cli:") ? cliDetail() : ""} />
  );
  const emptyNote = (): JSX.Element => (
    <EmptyNote
      label={`${modelLabel()}-empty`}
      text={t("providers.noModels")}
      detail={cliDetail()}
    />
  );

  return (
    <View class="min-w-0" accessibilityLabel="specialist-model-fields">
      <Row label={t("motores.target")} help={t("ux.hint.specialistCli")}>
        <View class="w-64 max-w-full min-w-0">
          <Select
            accessibilityLabel={destinationLabel()}
            value={destination()}
            items={destinations().map((item) => ({ value: item.value, title: item.label }))}
            onChange={(event) => {
              if (event.value !== null) setDestination(event.value);
            }}
            placement="bottom"
            align="start"
            offset={4}
            margin={8}
            cover={false}
            popupClass={PICKER_POPUP()}
            itemClass={PICKER_ITEM()}
            trigger={<SelectTrigger compact value={destinationTitle()} />}
          />
        </View>
      </Row>
      <Row label={t("settings.model")} help={t("ux.hint.specialistModel")}>
        {destination() === "default" ? (
          <View class="min-w-0 w-64 max-w-full">
            <Text class="line-clamp-1 min-w-0 text-sm text-foreground" accessibilityLabel={modelLabel()}>
              {inheritedOrchestrator()}
            </Text>
          </View>
        ) : (
        <View class="min-w-0 w-64 max-w-full gap-1">
          <View class="min-w-0 w-full flex-row items-center gap-1.5">
            <View class="min-w-0 flex-1">
              <ModelSearchSelect
                id={modelLabel()}
                value={currentModel()}
                options={modelChoices().map((option) => ({ value: option.value, title: option.label }))}
                placeholder={t("integrations.local.modelPlaceholder")}
                empty={emptyState()}
                onOpen={detectModels}
                onChange={setModel}
              />
            </View>
            <IconButton
              icon="RefreshCw"
              label={`${modelLabel()}-load-models`}
              hint={t("providers.loadModels")}
              disabled={modelsBusy()}
              onPress={detectModels}
              boxClass="size-8"
            />
          </View>
          {catalogEmpty() ? emptyNote() : null}
          {modelsBusy() ? (
            <Text class="text-xs text-muted-foreground" accessibilityLabel={`${modelLabel()}-models-busy`}>
              {t("integrations.local.working")}
            </Text>
          ) : null}
          {modelsError() === null ? null : <ErrorBanner text={modelsError()!} compact label={`${modelLabel()}-models-error`} />}
        </View>
        )}
      </Row>
      {destination() !== "default" && (levels().length > 0 || isSelectOpen(effortKey)) ? (
        <Row label={t("settings.effort")} help={t("ux.hint.effort")} stacked>
          <View class="min-w-0 w-64 max-w-full">
            <EffortSelect
              label={effortKey}
              value={effortValue()}
              levels={levels()}
              includeDefault
              choiceLabel={(value) => `${effortKey} ${value}`}
              onChange={setEffort}
              triggerClass="w-full"
            />
          </View>
        </Row>
      ) : null}
    </View>
  );
}

/** The two main model choices on the Providers page. */
export function MainModels() {
  return (
    <View class="min-w-0 gap-5" accessibilityLabel="main-models">
      <SectionCard title={t("settings.orchestrator")} icon="cpu">
        <OrchestratorModelFields />
      </SectionCard>
      <SectionCard title={t("tui.pick.specialistModel")} icon="bot">
        <SpecialistModelFields
          destinationLabel="main-specialist-destination"
          modelLabel="main-specialist-model"
          effortField="main-specialist-effort"
        />
      </SectionCard>
    </View>
  );
}
