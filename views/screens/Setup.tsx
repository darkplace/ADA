// First-run Setup: the legacy wizard's four steps (preferences, orchestrator, specialist, extras),
// a rail with each step's state, a progress bar, the final review and Open project. It replaces the
// whole shell until the three required steps are done (specs/setup-wizard); Settings → About reopens it.
// Every field saves through the store the Settings pages use, and readiness comes from `setup.ts`.
import { effect, token, Scroll, signal, Text, untracked, View, type JSX } from "nsh";
import { Button, Collapsible, Input, Select, Slider } from "nsh/base";
import { Glyph, GLYPH_SIZE, GlyphTile } from "../glyph";
import {
  LOCAL_ENDPOINT_PLACEHOLDER,
  STEPS,
  allReady,
  finishSetup,
  hasAvailableProviders,
  orchestratorOmitted,
  orchestratorSelectionText,
  readyCount,
  requiredTotal,
  savedOrchestratorReady,
  setupAgain,
  setupBusy,
  setupError,
  setupReview,
  setupStep,
  skipOrchestrator,
  skipSetup,
  stepReady,
  stepState,
  type StepId,
  type StepMeta,
  type StepState,
} from "../setup";
import {
  clearKey,
  commandCodeCredential,
  credentialBlocksModel,
  credentialSendMessage,
  credentialStatusTip,
  currentProvider,
  isCommandCodeProvider,
  isLang,
  isOpenCodeProvider,
  isSavedDefault,
  keyDraft,
  MODEL_MAX_CHARS,
  modelDraft,
  modelEffortsFor,
  modelOffered,
  opencodeCliReady,
  pairForDisplay,
  pairModelValid,
  providerAvailable,
  providerBusy,
  providerCredentialRejected,
  providerError,
  providerId,
  providerKeySaved,
  providerOpenCatalog,
  saveDefault,
  saveSettings,
  selectProvider,
  setKey,
  setLanguage,
  settingBool,
  settingStr,
  settings,
  settingsError,
  snapshot,
  t,
} from "../store";
import { fetchProviderModels, localModelsBusy, localModelsError, localModelsList, providerModelsBusy, providerModelsError, providerModelsMap, refreshLocalModelsIfStale, refreshRuntimeHealth, runtimeHealthBusy, runtimeHealthError, runtimeHealthMap } from "../wave4";
import type { ChainTarget, Provider } from "../types";
import { chain, runtimeDefault, runtimeModels, saveChain } from "../workspace";
import { MoneyRow, SettingChoice } from "./settings/controls";
import { ChipGroup, SearchableSelect, SelectTrigger, SwitchRow, modelOptions } from "../ui/inputs";
import { ActionButton, DISABLED, FOCUS, IconButton, InfoHint, round, type MarkName, fmt, fullTip, Tip } from "../ui/kit";
import { CredentialBadges, CredentialRejectionPanel } from "../ui/credential";
import { Badge, EmptyNote, EmptyState, ErrorBanner, Fact, Row, SectionCard } from "../ui/surfaces";
import { Meter } from "../ui/data";

const HTTP_URL = /^https?:\/\/\S+$/i;
const isLocalEngine = (provider: Provider | null): boolean =>
  provider !== null &&
  (provider.id === "local" || provider.id === "custom" || (provider.editableBaseUrl === true && !provider.keyRequired));

/** A local or OpenAI-compatible endpoint whose key is optional unless the endpoint asks for it. */
const optionalKeyProvider = (provider: Provider | null): boolean =>
  isLocalEngine(provider) && provider !== null && provider.keyRequired === false;

const baseUrlsRecord = (): Record<string, unknown> => {
  const raw = settings().baseUrls;
  return raw !== null && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
};

/** The endpoint stored for a local engine (`localEndpoint`) or any other editable provider (`baseUrls[id]`). */
const storedEndpointFor = (provider: Provider | null): string => {
  if (provider === null) return "";
  if (provider.id === "local") return settingStr("localEndpoint");
  const value = baseUrlsRecord()[provider.id];
  return typeof value === "string" ? value : "";
};

const saveEndpointFor = (provider: Provider, value: string): void => {
  if (provider.id === "local") {
    if (value !== settingStr("localEndpoint").trim()) saveSettings({ localEndpoint: value });
    return;
  }
  const baseUrls = baseUrlsRecord();
  const stored = typeof baseUrls[provider.id] === "string" ? (baseUrls[provider.id] as string).trim() : "";
  if (value === stored) return;
  saveSettings({ baseUrls: { ...baseUrls, [provider.id]: value } });
};

/** The host's rejected-endpoint copy for local/OpenAI-compatible providers. */
const endpointAuthError = (message: string): boolean => /http\s*401\b/i.test(message) || /rejected the request/i.test(message);

const CARD_MARK: Record<StepId, MarkName> = {
  preferences: "palette",
  orchestrator: "cpu",
  specialist: "bot",
  extras: "bell",
};

const STEP_INFO: Record<StepId, string> = {
  preferences: "setup.info.preferences",
  orchestrator: "setup.info.orchestrator",
  specialist: "setup.info.specialist",
  extras: "setup.info.extras",
};

const primary = `bg-primary px-4 py-2 hover:opacity-90 ${round("control")} ${FOCUS} ${DISABLED}`;
const outline = `border border-border px-4 py-2 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`;

const stateText = (state: StepState): string =>
  state === "ready" ? t("setup.state.ready") : state === "needs" ? t("setup.state.needs") : t("setup.optional");

// ---- Shared readiness details -----------------------------------------------------------------

/** The real model catalog of a provider, from the snapshot and the detected model list. */
const catalogFor = (current: Provider | null): string[] => {
  if (current === null) return [];
  // An unavailable key-required provider stays empty until its real catalog loads.
  if (!providerAvailable(current) && current.keyRequired) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  const add = (raw: string): void => {
    const id = raw.trim();
    if (id === "" || seen.has(id)) return;
    seen.add(id);
    out.push(id);
  };
  for (const model of current.models ?? []) if (modelOffered(current, model)) add(model);
  for (const model of providerModelsMap()[current.id] ?? []) if (modelOffered(current, model)) add(model);
  if (current.id === "local") for (const model of localModelsList()) add(model.id);
  return out;
};

/** Every provider can take an API key; local endpoints and OpenAI-compatible endpoints included. */
const hideKeyRowFor = (prov: Provider | null): boolean => prov === null;

/** The concrete reason the orchestrator Save is disabled (or what is still missing), or null when ready. */
function orchestratorMissing(): string | null {
  const prov = currentProvider();
  if (prov === null) return t("setup.saveNeedProvider");
  if (providerBusy() !== null) return t("settings.saving");
  if (keyDraft().trim() !== "" && !hideKeyRowFor(prov)) return null;
  if (credentialBlocksModel(prov, modelDraft().trim())) {
    return credentialSendMessage(prov) || t("providers.rejectedHint");
  }
  const catalog = catalogFor(prov);
  if (!providerAvailable(prov) && prov.keyRequired && prov.hasKey !== true && !hideKeyRowFor(prov)) {
    return t("setup.saveNeedKey");
  }
  const model = modelDraft().trim();
  if (providerOpenCatalog(prov.id)) {
    if (model === "" || model.length > MODEL_MAX_CHARS || !pairModelValid(prov.id, model)) return t("setup.saveNeedModel");
    return null;
  }
  if (catalog.length === 0) return t("setup.saveNeedCatalog");
  if (model === "" || !catalog.includes(model)) return t("setup.saveNeedModel");
  return null;
}

const pendingRequired = (): StepMeta[] => STEPS.filter((step) => step.required && !stepReady(step.id));

const pendingRequiredText = (): string =>
  fmt(t("setup.pendingRequired"), { steps: pendingRequired().map((step) => t(step.key)).join(", ") });

/** The concrete missing requirement of a step, in plain language. */
function stepMissing(id: StepId): string {
  switch (id) {
    case "preferences": {
      const hasLanguage = settingStr("language") !== "";
      const hasTheme = settingStr("theme") !== "";
      if (!hasLanguage && !hasTheme) return t("setup.miss.languageTheme");
      if (!hasLanguage) return t("setup.miss.language");
      return t("setup.miss.theme");
    }
    case "orchestrator": {
      const missing = orchestratorMissing();
      if (missing !== null) return missing;
      // The draft is valid but the saved selection has not changed yet.
      const prov = currentProvider();
      const typed = prov !== null && keyDraft().trim() !== "" && !hideKeyRowFor(prov);
      return typed ? t("setup.keyHelp") : t("setup.readyToSave");
    }
    case "specialist":
      return t("setup.miss.specialistModel");
    default:
      return t("setup.stepNotReady");
  }
}

const languageOptionsList = (): { value: string; title: string }[] => {
  const choices = snapshot().settingsChoices;
  const detected = snapshot().locale;
  const detectedLabel = choices.languages.find((language) => language.code === detected)?.label ?? detected;
  return [
    { value: "system", title: fmt(t("setup.systemLanguage"), { language: detectedLabel }) },
    ...choices.languages.map((language) => ({ value: language.code, title: language.label })),
  ];
};

const languageLabelText = (): string => {
  const value = settingStr("language");
  return languageOptionsList().find((option) => option.value === value)?.title ?? value;
};

const themeLabelText = (): string => {
  const value = settingStr("theme");
  return snapshot().settingsChoices.themes.find((theme) => theme.id === value)?.label ?? value;
};

// ---- Pieces -----------------------------------------------------------------------------------

/** Ready, Needs you or Optional: the shared badge in the state's tone (the state colours of DESIGN.md). */
function StatePill(props: { state: StepState }) {
  const tone = (): "ok" | "warn" | "neutral" => (props.state === "ready" ? "ok" : props.state === "needs" ? "warn" : "neutral");
  const icon = (): "CheckCircle2" | "CircleAlert" | undefined =>
    props.state === "ready" ? "CheckCircle2" : props.state === "needs" ? "CircleAlert" : undefined;
  return (
    <Badge
      label={`setup-state ${props.state}`}
      text={stateText(props.state)}
      tone={tone()}
      icon={icon()}
    />
  );
}

/** The step's card: title, state pill, visible description, optional note, and the concrete missing requirement. */
function StepCard(props: { step: StepMeta; children?: JSX.Element }) {
  const state = (): StepState => stepState(props.step);
  return (
    <View class="gap-3" accessibilityLabel={`step-card ${props.step.id}`}>
      <SectionCard
        title={t(props.step.key)}
        icon={CARD_MARK[props.step.id]}
        action={
          <View class="flex-row items-center gap-2">
            {!props.step.required && state() === "ready" ? (
              <Badge label={`step-optional-badge ${props.step.id}`} text={t("setup.optional")} tone="neutral" />
            ) : null}
            <StatePill state={state()} />
          </View>
        }
      >
        <View class="gap-1 border-b border-border/50 px-5 py-3" accessibilityLabel={`step-description ${props.step.id}`}>
          <Text class="min-w-0 text-sm text-muted-foreground">{t(STEP_INFO[props.step.id])}</Text>
          {props.step.required ? null : (
            <Text class="min-w-0 text-xs text-muted-foreground" accessibilityLabel={`step-optional-note ${props.step.id}`}>
              {t("setup.optionalNote")}
            </Text>
          )}
        </View>
        {props.children}
        {props.step.required && state() === "needs" ? (
          <View class="flex-row items-start gap-2 border-t border-border px-5 py-3" accessibilityLabel={`step-needs ${props.step.id}`}>
            <Glyph name="CircleAlert" size={GLYPH_SIZE.action} tone="warning" />
            <Text class="min-w-0 flex-1 text-sm" style={{ color: token("warning") }} accessibilityLabel={`step-missing ${props.step.id}`}>
              {stepMissing(props.step.id)}
            </Text>
          </View>
        ) : null}
      </SectionCard>
    </View>
  );
}

// ---- The four steps ---------------------------------------------------------------------------

function Preferences() {
  const choices = () => snapshot().settingsChoices;
  const radius = signal<number | null>(null);
  const shown = (): number => radius() ?? (typeof settings().cornerRadius === "number" ? (settings().cornerRadius as number) : choices().cornerRadius.default);
  const pickLanguage = (code: string) => {
    if (code === "system") {
      saveSettings({ language: "system" });
      return;
    }
    if (isLang(code)) setLanguage(code);
    else saveSettings({ language: code });
  };
  return (
    <View>
      <Row label={t("settings.language")}>
        <Select
          accessibilityLabel={t("settings.language")}
          value={settingStr("language")}
          items={languageOptionsList()}
          onChange={(e) => {
            if (e.value !== null) pickLanguage(e.value);
          }}
          popupClass={`max-h-64 border border-border bg-popover p-1 shadow-md ${round("control")}`}
          itemClass={`flex-row items-center px-2 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-accent ${round("control")}`}
          trigger={<SelectTrigger class="w-72" value={languageLabelText()} />}
        />
      </Row>
      <Row label={t("settings.theme")} stacked>
        <View class="flex-row flex-wrap gap-2">
          {choices().themes.map((theme) => (
            <Button
              accessibilityLabel={`theme ${theme.id}`}
              selected={settingStr("theme") === theme.id}
              onPress={() => saveSettings({ theme: theme.id })}
              class={`w-52 flex-row items-center gap-2 border border-border p-2 hover:bg-accent selected:border-primary ${round("card")} ${FOCUS} ${DISABLED}`}
            >
              <View
                class={`h-8 w-10 shrink-0 flex-row overflow-hidden border border-border ${round("control")}`}
                style={{ backgroundColor: theme.swatch[0] }}
                accessibilityLabel={`theme-swatch ${theme.id}`}
              >
                <View class="h-8 w-3" style={{ backgroundColor: theme.swatch[1] }} />
                <View class="h-8 w-3" style={{ backgroundColor: theme.swatch[2] }} />
                <View class="h-8 w-3" style={{ backgroundColor: theme.swatch[3] }} />
              </View>
              <Text class="line-clamp-1 min-w-0 flex-1 text-xs font-medium text-foreground">{theme.label}</Text>
              {settingStr("theme") === theme.id ? (
                <View accessibilityLabel={`theme-check ${theme.id}`}>
                  <Glyph name="Check" size={GLYPH_SIZE.section} tone="primary" />
                </View>
              ) : null}
            </Button>
          ))}
        </View>
      </Row>
      <Row label={t("settings.cornerRadius")} help={t("settings.cornerRadiusHint")}>
        <View class="w-72 flex-row items-center gap-3">
          <View class="flex-1">
            <Slider
              accessibilityLabel={t("settings.cornerRadius")}
              min={choices().cornerRadius.min}
              max={choices().cornerRadius.max}
              step={1}
              value={shown()}
              onChange={(e) => radius.set(typeof e.value === "number" ? e.value : null)}
              onChangeEnd={(e) => {
                radius.set(null);
                if (typeof e.value === "number" && e.value !== settings().cornerRadius) saveSettings({ cornerRadius: e.value });
              }}
              trackClass="h-6 justify-center"
              indicatorClass="h-1.5 rounded-full bg-background"
              rangeClass="rounded-full bg-primary"
              thumbClass="h-4 w-4 rounded-full bg-primary"
            />
          </View>
          <Text class="w-10 text-end font-mono text-xs text-muted-foreground" accessibilityLabel="corner-radius-value">{`${shown()}px`}</Text>
        </View>
      </Row>
    </View>
  );
}

/** Key saved / No key needed / No key, from the snapshot's `hasKey` (`null` is a keyring that could not be read). */
const keyText = (provider: Provider | null): string => {
  if (provider === null) return "";
  if (providerCredentialRejected(provider)) return t("credentials.state.rejected");
  if (isCommandCodeProvider(provider.id)) {
    return commandCodeCredential(provider) ? t("common.ready") : t("commandcode.credentialMissing");
  }
  if (provider.hasKey === true) return t("providers.keySaved");
  if (isOpenCodeProvider(provider.id)) return t("providers.keyMissing");
  if (optionalKeyProvider(provider)) return t("keyOptional");
  if (!provider.keyRequired) return t("providers.keyNotRequired");
  return provider.hasKey === false ? t("providers.keyMissing") : "";
};

function ProviderError() {
  return (
    <View>
      {providerError() === null ? null : (
        <Text class="px-4 pb-3 text-sm text-destructive" accessibilityLabel="provider-error">
          {providerError()?.message ?? ""}
        </Text>
      )}
    </View>
  );
}

function Orchestrator() {
  const endpoint = signal(storedEndpointFor(currentProvider()));
  const detectError = signal<string | null>(null);
  const provider = (): Provider | null => currentProvider();
  const localSelected = (): boolean => isLocalEngine(provider());
  const usable = (): boolean => snapshot().keyringStatus.available;
  const catalogModels = (): string[] => catalogFor(provider());
  const catalogEmpty = (): boolean => provider() !== null && catalogModels().length === 0;
  const effortModel = (): string => {
    const current = provider();
    if (current === null) return "";
    const draft = pairForDisplay(current.id, modelDraft()).model.trim();
    if (draft !== "") return draft;
    return snapshot().selectedProvider === current.id ? snapshot().selectedModel.trim() : "";
  };
  const busyModels = (current: Provider | null): boolean =>
    current === null ? false : providerModelsBusy()[current.id] === true;
  const modelError = (): string | null => {
    const current = provider();
    if (current === null) return null;
    const explicit = detectError();
    if (explicit !== null) return explicit;
    const raw = providerModelsError()[current.id] ?? (current.id === "local" ? localModelsError() : null);
    if (raw !== null && isLocalEngine(current) && endpointAuthError(raw)) return t("setup.localKeyError");
    return raw;
  };
  effect(() => {
    const current = provider();
    const draft = modelDraft();
    const valid = draft === "" || (current !== null && pairModelValid(current.id, draft));
    untracked(() => {
      if (current !== null && draft !== "" && !valid) modelDraft.set("");
    });
  });
  // The endpoint field follows the selected provider's stored endpoint when switching providers.
  let endpointProvider = providerId();
  effect(() => {
    const id = providerId();
    const current = provider();
    if (id === endpointProvider) return;
    endpointProvider = id;
    untracked(() => endpoint.set(storedEndpointFor(current)));
  });
  // Save with a typed key stores it and, once the shell confirms it, refreshes this provider's
  // real catalog; the provider stays selected so the next Save persists the chosen model. The
  // saved signal only changes on a successful mutation, so a failed request never starts a loop.
  let keyNonce = providerKeySaved()?.nonce ?? 0;
  let pendingDetect: string | null = null;
  const commitEndpoint = (): boolean => {
    const value = endpoint().trim();
    if (value !== "" && !HTTP_URL.test(value)) {
      detectError.set(t("integrations.local.problem.endpoint"));
      return false;
    }
    detectError.set(null);
    const current = provider();
    if (current !== null && isLocalEngine(current)) saveEndpointFor(current, value);
    return true;
  };
  const detectModels = (current: Provider) => {
    if (providerModelsBusy()[current.id] === true) return;
    const local = isLocalEngine(current);
    if (local) {
      const value = endpoint().trim();
      if (value === "") {
        detectError.set(t("providers.endpointMissing"));
        return;
      }
      if (!HTTP_URL.test(value)) {
        detectError.set(t("integrations.local.problem.endpoint"));
        return;
      }
      saveEndpointFor(current, value);
      detectError.set(null);
      fetchProviderModels(current.id, value);
      return;
    }
    detectError.set(null);
    fetchProviderModels(current.id);
  };
  effect(() => {
    const event = providerKeySaved();
    untracked(() => {
      if (event === null || event.nonce === keyNonce) return;
      keyNonce = event.nonce;
      const current = provider();
      if (current === null || current.id !== event.provider) return;
      const wanted = pendingDetect === null || pendingDetect === current.id;
      pendingDetect = null;
      if (!wanted) return;
      detectModels(current);
    });
  });
  const hideKeyRow = (): boolean => hideKeyRowFor(provider());
  const keyTyped = (): boolean => keyDraft().trim() !== "" && !hideKeyRow();
  const chosenModel = (): string => modelDraft().trim();
  const switchProvider = (id: string) => {
    if (id === providerId()) return;
    const current = provider();
    if (current !== null && isLocalEngine(current)) {
      const value = endpoint().trim();
      if (value === "" || HTTP_URL.test(value)) saveEndpointFor(current, value);
    }
    pendingDetect = null;
    detectError.set(null);
    selectProvider(id);
    const next = snapshot().providers.find((row) => row.id === id) ?? null;
    endpointProvider = id;
    endpoint.set(storedEndpointFor(next));
  };
  const reloadModels = () => {
    const current = provider();
    if (current === null || providerModelsBusy()[current.id] === true || providerBusy() !== null) return;
    if (isLocalEngine(current) && !commitEndpoint()) return;
    if (keyTyped()) {
      pendingDetect = snapshot().keyringStatus.available ? current.id : null;
      setKey();
      return;
    }
    pendingDetect = null;
    detectModels(current);
  };
  const canSave = (): boolean => {
    const prov = provider();
    if (prov === null) return false;
    if (keyTyped()) return true;
    if (credentialBlocksModel(prov, chosenModel())) return false;
    const model = chosenModel();
    if (model === "" || model.length > MODEL_MAX_CHARS) return false;
    if (providerOpenCatalog(prov.id)) return pairModelValid(prov.id, model);
    return catalogModels().includes(model);
  };
  const saveOrchestrator = () => {
    const prov = provider();
    if (prov === null || providerBusy() !== null || !canSave()) return;
    if (keyTyped()) {
      if (isLocalEngine(prov) && !commitEndpoint()) return;
      pendingDetect = snapshot().keyringStatus.available ? prov.id : null;
      setKey();
      return;
    }
    saveDefault();
  };
  const keyPlaceholder = (): string => {
    const prov = provider();
    if (prov === null) return t("providers.apiKey");
    if (optionalKeyProvider(prov)) return t("setup.optionalKeyPlaceholder");
    if (prov.keyPlaceholder !== "") return prov.keyPlaceholder;
    if (prov.keyRequired === false && !isOpenCodeProvider(prov.id)) return t("setup.optional");
    return t("providers.apiKey");
  };
  const saved = (): boolean => isSavedDefault() && savedOrchestratorReady();
  const saveDisabled = (): boolean =>
    !canSave() || providerBusy() !== null || (isSavedDefault() && !keyTyped());
  const saveNote = (): string => {
    if (providerBusy() !== null) return t("settings.saving");
    if (!saveDisabled()) return canSave() ? (keyTyped() ? t("setup.keyHelp") : t("setup.readyToSave")) : "";
    if (saved() && !keyTyped()) return t("setup.saveAlreadyActive");
    return orchestratorMissing() ?? "";
  };
  return (
    <View>
      {snapshot().providers.length > 0 ? (
        <>
          <Row label={t("settings.provider")} stacked>
            <View class="min-w-0 gap-1.5">
              <ChipGroup
                start
                field="provider"
                value={providerId()}
                options={snapshot().providers.map((row) => ({ value: row.id, label: row.label }))}
                onChange={(id) => switchProvider(id)}
              />
              <Text class="text-xs text-muted-foreground" accessibilityLabel="provider-help">
                {t("setup.providerHelp")}
              </Text>
            </View>
          </Row>
          {localSelected() ? (
            <Row label={t("integrations.local.endpoint")} stacked>
              <View class="min-w-0 gap-2">
                <Input
                  accessibilityLabel={t("integrations.local.endpoint")}
                  value={endpoint()}
                  onChange={(e) => endpoint.set(e.value)}
                  onSubmit={commitEndpoint}
                  onBlur={commitEndpoint}
                  placeholder={LOCAL_ENDPOINT_PLACEHOLDER}
                  class={`w-full min-w-0 border border-border bg-card px-3 py-2 text-foreground focus:border-primary ${round("control")}`}
                />
                <Text class="text-xs text-muted-foreground" accessibilityLabel="local-endpoint-help">
                  {t("setup.endpointHelp")}
                </Text>
              </View>
            </Row>
          ) : null}
          {hideKeyRow() ? null : (
            <Row label={t("settings.apiKey", "setup")} stacked>
              <View class="min-w-0 gap-2">
                <View class="flex-row flex-wrap items-center gap-2">
                  <Text class="text-xs text-muted-foreground" accessibilityLabel="key-status">
                    {keyText(provider())}
                  </Text>
                  {provider() === null || (provider()!.credentialSource === undefined && provider()!.credentialState === undefined) ? null : (
                    <CredentialBadges provider={() => provider()!} labelPrefix="setup credential" />
                  )}
                  {provider() !== null && isOpenCodeProvider(provider()!.id) ? (
                    <Tip tip={fullTip(opencodeCliReady(provider()) ? t("opencode.cliTip") : t("opencode.cliMissingHint"))}>
                      <Badge
                        label="setup-cli-status"
                        tone={opencodeCliReady(provider()) ? "ok" : "warn"}
                        text={opencodeCliReady(provider()) ? t("opencode.cliReady") : t("opencode.cliMissing")}
                        icon="Terminal"
                      />
                    </Tip>
                  ) : null}
                  {provider() !== null && isCommandCodeProvider(provider()!.id) ? (
                    <InfoHint label={t("settings.apiKey", "setup")} text={credentialStatusTip(provider()) || t("commandcode.keyTip")} />
                  ) : null}
                </View>
                {provider() === null ? null : (
                  <CredentialRejectionPanel provider={() => provider()!} label="setup-credential-rejected" />
                )}
                <Input
                  accessibilityLabel={t("settings.apiKey", "setup")}
                  masked
                  autoCorrect={false}
                  autoCapitalize="none"
                  value={keyDraft()}
                  onChange={(e) => keyDraft.set(e.value)}
                  onSubmit={saveOrchestrator}
                  placeholder={keyPlaceholder()}
                  class={`w-full min-w-0 border border-border bg-card px-3 py-2 text-foreground focus:border-primary ${round("control")}`}
                />
                <Text class="text-xs text-muted-foreground" accessibilityLabel="setup-key-help">
                  {optionalKeyProvider(provider()) ? t("setup.optionalKeyHelp") : t("setup.keyHelp")}
                </Text>
                <View class="flex-row flex-wrap items-center gap-2">
                  <Button accessibilityLabel={t("providers.clearKey")} onPress={clearKey} disabled={providerBusy() !== null || !usable()} class={outline}>
                    <Text class="text-sm text-foreground">{t("providers.clearKey")}</Text>
                  </Button>
                </View>
              </View>
            </Row>
          )}
          <ProviderError />
          <Row label={t("settings.model")} stacked>
            <View class="min-w-0 gap-2">
              <View class="min-w-0 w-64 max-w-full flex-row items-center gap-1.5">
                <View class="min-w-0 flex-1">
                  <SearchableSelect
                    compact
                    openKey="setup-orchestrator-model"
                    label={t("settings.model")}
                    value={provider() === null ? "" : pairForDisplay(provider()!.id, modelDraft()).model}
                    options={
                      provider() === null
                        ? []
                        : modelOptions(
                            [catalogModels()],
                            pairForDisplay(provider()!.id, modelDraft()).model !== ""
                              ? pairForDisplay(provider()!.id, modelDraft()).model
                              : undefined,
                          )
                    }
                    placeholder={t("integrations.local.modelPlaceholder")}
                    disabled={provider() === null}
                    empty={<EmptyNote text={t("setup.orchestratorModelsEmpty")} />}
                    onChange={(model) => modelDraft.set(model)}
                  />
                </View>
                <IconButton
                  icon="RefreshCw"
                  label={provider() === null ? "provider-load-models" : `provider-load-models-${provider()!.id}`}
                  hint={t("setup.orchestratorReload")}
                  disabled={provider() === null || busyModels(provider()) || providerBusy() !== null}
                  onPress={reloadModels}
                  boxClass="size-8"
                />
              </View>
              <Text class="text-xs text-muted-foreground" accessibilityLabel="setup-model-help">
                {t("setup.modelHelp")}
              </Text>
              {catalogEmpty() ? (
                <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2">
                  <EmptyNote label="setup-orchestrator-models-empty" text={t("setup.orchestratorModelsEmpty")} />
                  <ActionButton
                    small
                    icon="RefreshCw"
                    label={t("setup.orchestratorReload")}
                    accessibilityLabel="setup-orchestrator-reload"
                    disabled={provider() === null || busyModels(provider()) || providerBusy() !== null}
                    onPress={reloadModels}
                  />
                </View>
              ) : null}
              {busyModels(provider()) ? (
                <Text class="text-xs text-muted-foreground" accessibilityLabel="models-busy">
                  {t("integrations.local.working")}
                </Text>
              ) : null}
              {modelError() === null ? null : <ErrorBanner compact label="models-error" text={modelError()!} />}
            </View>
          </Row>
          {provider() === null ? null : (
            <SettingChoice
              field="orchestratorEffort"
              label={t("setup.orchestratorEffort")}
              options={modelEffortsFor(provider()!.id, effortModel()).map((effort) => ({ value: effort, label: effort }))}
            />
          )}
          <View class="flex-row flex-wrap items-center justify-between gap-3 px-5 py-3" accessibilityLabel="orchestrator-save-row">
            <View class="min-w-0 flex-1 gap-1">
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-xs text-muted-foreground" accessibilityLabel="saved-default">
                  {orchestratorSelectionText()}
                </Text>
                {saved() ? (
                  <Badge label="setup-saved-selection" text={t("setup.savedSelection")} tone="neutral" icon="Check" />
                ) : null}
                {orchestratorOmitted() ? (
                  <Badge label="setup-orchestrator-skipped" text={t("setup.orchestratorSkipped")} tone="neutral" />
                ) : null}
              </View>
              {saveNote() === "" ? null : (
                <Text
                  class="text-xs"
                  style={{ color: token(saveDisabled() ? "warning" : "muted-foreground") }}
                  accessibilityLabel="save-reason"
                >
                  {saveNote()}
                </Text>
              )}
            </View>
            <View class="flex-row flex-wrap items-center gap-2">
              {!hasAvailableProviders() && !orchestratorOmitted() ? (
                <Button accessibilityLabel={t("setup.orchestratorSkip")} onPress={skipOrchestrator} class={outline}>
                  <Text class="text-sm text-foreground">{t("setup.orchestratorSkip")}</Text>
                </Button>
              ) : null}
              <Button accessibilityLabel={t("common.save")} onPress={saveOrchestrator} disabled={saveDisabled()} class={primary}>
                <Text class="text-sm text-primary-foreground">{providerBusy() !== null ? t("settings.saving") : t("common.save")}</Text>
              </Button>
            </View>
          </View>
        </>
      ) : (
        <View class="gap-3 px-5 py-4" accessibilityLabel="setup-orchestrator-empty">
          <EmptyState
            icon="Plug"
            label="setup-orchestrator-no-providers"
            text={t("setup.orchestratorNoProviders")}
            action={
              orchestratorOmitted()
                ? undefined
                : {
                    label: t("setup.orchestratorSkip"),
                    accessibilityLabel: t("setup.orchestratorSkip"),
                    onPress: skipOrchestrator,
                  }
            }
          />
          {orchestratorOmitted() ? (
            <View class="flex-row justify-end">
              <Badge label="setup-orchestrator-skipped" text={t("setup.orchestratorSkipped")} tone="neutral" />
            </View>
          ) : null}
        </View>
      )}
    </View>
  );
}

const specialistTarget = (runtime: string, model: string): ChainTarget => ({ runtime, model, engine: "cli" });

const isDefaultRuntime = (): boolean => {
  const value = settingStr("specialistRuntime");
  return value === "" || value === "default";
};

/** The inherited orchestrator model shown while the specialist destination uses the orchestrator. */
const inheritedOrchestrator = (): string => {
  if (!savedOrchestratorReady()) {
    return orchestratorOmitted() ? t("setup.orchestratorSkipped") : t("setup.inheritedNone");
  }
  const provider = settingStr("provider") || snapshot().selectedProvider;
  const model = settingStr("model") || snapshot().selectedModel;
  const pair = pairForDisplay(provider, model);
  if (pair.provider === "" && pair.model === "") return t("setup.inheritedNone");
  if (pair.provider === "") return pair.model;
  return `${pair.provider} · ${pair.model === "" ? t("common.none") : pair.model}`;
};

function Specialist() {
  const runtimes = () => snapshot().workspaceChoices?.runtimes ?? [];
  const runtime = (): string => settingStr("specialistRuntime");
  const cliOpen = signal(!isDefaultRuntime());
  const fallback = (): string => {
    if (isDefaultRuntime()) return "";
    const second = chain("specialist")[1]?.runtime ?? "";
    return second === runtime() ? "" : second;
  };
  const selectRuntime = (next: string) => {
    if (next === "default") {
      cliOpen.set(false);
      saveSettings({ specialistRuntime: "default", specialistModel: "", specialistChain: [] });
      return;
    }
    cliOpen.set(true);
    const rest = chain("specialist").slice(1).filter((row) => row.runtime !== next);
    saveChain("specialist", [specialistTarget(next, runtimeDefault(next)), ...rest]);
  };
  const selectModel = (model: string) => {
    saveChain("specialist", [{ ...chain("specialist")[0], runtime: runtime(), model }, ...chain("specialist").slice(1)]);
  };
  const selectFallback = (next: string) => {
    const head = { ...chain("specialist")[0], runtime: runtime(), model: settingStr("specialistModel") };
    saveChain("specialist", next === "" ? [head] : [head, specialistTarget(next, runtimeDefault(next))]);
  };
  const label = (id: string): string => runtimes().find((row) => row.id === id)?.label ?? id;
  const catalogModels = (): string[] =>
    isDefaultRuntime() ? [] : [...runtimeModels(runtime()), ...(runtimeHealthMap()[runtime()]?.models ?? [])];
  const catalogEmpty = (): boolean => !isDefaultRuntime() && catalogModels().length === 0;
  const cliDetail = (): string => (isDefaultRuntime() ? "" : (runtimeHealthMap()[runtime()]?.detail ?? "")).trim();
  const specialistModelsBusy = (): boolean => !isDefaultRuntime() && runtimeHealthBusy()[runtime()] === true;
  const specialistModelsError = (): string | null => (isDefaultRuntime() ? null : runtimeHealthError());
  const detectSpecialistModels = (): void => {
    if (isDefaultRuntime() || runtimeHealthBusy()[runtime()] === true) return;
    refreshRuntimeHealth(runtime());
  };
  const emptyState = (): JSX.Element => {
    const detail = cliDetail();
    return <EmptyNote padded text={t("providers.noModels")} detail={detail} />;
  };
  const emptyNote = (): JSX.Element => {
    const detail = cliDetail();
    return (
      <EmptyNote
        label="setup-specialist-models-empty"
        text={t("providers.noModels")}
        detail={detail}
      />
    );
  };
  return (
    <View>
      <Row label={t("setup.primaryRuntime")} stacked>
        <View class="flex-row flex-wrap items-center gap-2">
          <ChipGroup
            start
            field="runtime"
            value={isDefaultRuntime() ? "default" : ""}
            options={[{ value: "default", label: t("setup.specialistDefault") }]}
            onChange={() => selectRuntime("default")}
          />
          {isDefaultRuntime() ? null : <Badge label="specialist-cli-selected" text={label(runtime())} tone="neutral" />}
        </View>
      </Row>
      {isDefaultRuntime() ? (
        <Fact
          label={t("setup.inheritedModel")}
          value={inheritedOrchestrator()}
        />
      ) : null}
      <View class="border-b border-border/50 px-5 py-3">
        <View class="min-w-0 gap-1">
        <Collapsible
          open={cliOpen()}
          reveal
          content={
            cliOpen() ? (
            <View class="min-w-0 gap-3 pt-3" accessibilityLabel="specialist-clis">
              <ChipGroup
                start
                field="runtime"
                value={isDefaultRuntime() ? "" : runtime()}
                options={runtimes().map((row) => ({ value: row.id, label: label(row.id) }))}
                onChange={(next) => {
                  if (next !== "" && next !== "default") selectRuntime(next);
                }}
              />
              {isDefaultRuntime() ? null : (
                <View class="min-w-0 gap-3">
                  <View class="min-w-0 gap-2">
                    <Text class="text-xs text-muted-foreground">{t("setup.specialist")}</Text>
                    <View class="min-w-0 w-64 max-w-full flex-row items-center gap-1.5">
                      <View class="min-w-0 flex-1">
                        <SearchableSelect
                          compact
                          openKey="setup-specialist-model"
                          label={t("settings.model")}
                          value={settingStr("specialistModel")}
                          options={modelOptions([catalogModels()], settingStr("specialistModel"))}
                          placeholder={t("integrations.local.modelPlaceholder")}
                          empty={emptyState()}
                          onChange={selectModel}
                        />
                      </View>
                      <IconButton
                        icon="RefreshCw"
                        label="setup-specialist-load-models"
                        hint={t("providers.loadModels")}
                        disabled={specialistModelsBusy()}
                        onPress={detectSpecialistModels}
                        boxClass="size-8"
                      />
                    </View>
                    {catalogEmpty() ? emptyNote() : null}
                    {specialistModelsBusy() ? (
                      <Text class="text-xs text-muted-foreground" accessibilityLabel="setup-specialist-models-busy">
                        {t("integrations.local.working")}
                      </Text>
                    ) : null}
                    {specialistModelsError() === null ? null : (
                      <ErrorBanner compact label="setup-specialist-models-error" text={specialistModelsError()!} />
                    )}
                  </View>
                  <View class="min-w-0 gap-2">
                    <Text class="text-xs text-muted-foreground">{t("setup.fallback")}</Text>
                    <ChipGroup
                      start
                      field="fallback"
                      value={fallback() === "" ? "none" : fallback()}
                      options={[{ value: "none", label: t("common.none") }, ...runtimes().filter((row) => row.id !== runtime()).map((row) => ({ value: row.id, label: label(row.id) }))]}
                      onChange={(next) => selectFallback(next === "none" ? "" : next)}
                    />
                  </View>
                </View>
              )}
            </View>
            ) : (
              <View />
            )
          }
        >
          <Button
            accessibilityLabel="specialist-clis-toggle"
            selected={cliOpen()}
            onPress={() => cliOpen.set(!cliOpen())}
            class={`w-full flex-row items-center justify-between gap-2 border border-border/70 bg-background/30 px-3 py-2 text-start hover:bg-accent/60 ${round("control")} ${FOCUS} ${DISABLED}`}
          >
            <View class="flex-row items-center gap-2">
              <Glyph name={cliOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs font-medium text-foreground">{t("asset.advanced")}</Text>
            </View>
          </Button>
        </Collapsible>
        {cliOpen() ? null : (
          <Text class="text-xs text-muted-foreground" accessibilityLabel="specialist-advanced-hint">
            {t("setup.advancedHint")}
          </Text>
        )}
        </View>
      </View>
    </View>
  );
}

function Extras() {
  const budget = (key: string): number => (typeof settings()[key] === "number" ? (settings()[key] as number) : 0);
  return (
    <View>
      <SwitchRow label={t("setup.nativeNotifications")} checked={settingBool("nativeNotifications")} onChange={(checked) => saveSettings({ nativeNotifications: checked })} />
      <MoneyRow label={t("setup.monthlyCap")} value={budget("budgetMonthlyUsd")} onSave={(value) => saveSettings({ budgetMonthlyUsd: value })} />
      <MoneyRow label={t("setup.taskCap")} value={budget("budgetTaskUsd")} onSave={(value) => saveSettings({ budgetTaskUsd: value })} />
    </View>
  );
}

// ---- Review -----------------------------------------------------------------------------------

function Review() {
  const runtimeName = (): string => {
    const runtime = settingStr("specialistRuntime");
    if (runtime === "" || runtime === "default") return t("setup.sameAsOrchestrator");
    return snapshot().workspaceChoices?.runtimes.find((row) => row.id === runtime)?.label ?? runtime;
  };
  const specialistValue = (): string => {
    if (!stepReady("specialist")) return t("setup.miss.specialistModel");
    if (isDefaultRuntime()) {
      return `${runtimeName()} · ${inheritedOrchestrator()}`;
    }
    return `${runtimeName()} · ${settingStr("specialistModel")}`;
  };
  const caps = (): string =>
    [
      Number(settings().budgetMonthlyUsd) > 0 ? `${t("setup.monthlyCap")}: $${settings().budgetMonthlyUsd}` : "",
      Number(settings().budgetTaskUsd) > 0 ? `${t("setup.taskCap")}: $${settings().budgetTaskUsd}` : "",
    ]
      .filter((part) => part !== "")
      .join(" · ") || t("setup.noCaps");
  const preferencesValue = (): string => `${languageLabelText()} · ${themeLabelText()}`;
  return (
    <SectionCard title={t("setup.reviewTitle")} icon="check" info={t("setup.reviewSummaryInfo")}>
      {allReady() ? null : (
        <View class="flex-row items-start gap-2 border-b border-border/50 px-5 py-3" accessibilityLabel="review-pending">
          <Glyph name="CircleAlert" size={GLYPH_SIZE.action} tone="warning" />
          <Text class="min-w-0 flex-1 text-sm" style={{ color: token("warning") }}>
            {pendingRequiredText()}
          </Text>
        </View>
      )}
      <Fact label={t("setup.preferences")} value={preferencesValue()} />
      <Fact label={t("setup.orchestrator")} value={orchestratorSelectionText()} />
      <Fact label={t("setup.specialist")} value={specialistValue()} />
      <Fact label={t("setup.limits")} value={caps()} />
    </SectionCard>
  );
}

// ---- The window -------------------------------------------------------------------------------

function Header() {
  return (
    <View class="shrink-0 flex-row items-center justify-between gap-3">
      <View class="min-w-0 flex-1 flex-row items-center gap-3">
        <GlyphTile name="Sparkles" tone="primary" />
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-xs font-semibold tracking-wider text-muted-foreground">{setupAgain() ? t("setup.title") : t("setup.firstRun")}</Text>
          <Text class="line-clamp-1 text-lg font-semibold text-foreground" accessibilityLabel="screen-title">
            {setupAgain() ? t("setup.title") : t("setup.welcome")}
          </Text>
        </View>
      </View>
      <View
        class={`border px-2.5 py-0.5 ${round("chip")} ${allReady() ? "border-primary bg-accent" : "border-border"}`}
        accessibilityLabel="header-badge"
      >
        <Text class="text-xs text-foreground">{fmt(t("setup.requiredProgress"), { ready: readyCount(), total: requiredTotal })}</Text>
      </View>
    </View>
  );
}

const position = (): number => (setupReview() ? STEPS.length : setupStep() + 1);

function Rail() {
  return (
    <View class={`w-64 shrink-0 gap-2 self-start border border-border bg-card p-3 ${round("surface")}`} accessibilityLabel="setup-rail">
      <Text class="text-xs text-muted-foreground" accessibilityLabel="step-of">
        {fmt(t("setup.stepOf"), { n: position(), total: STEPS.length })}
      </Text>
      <Meter value={position()} scale={STEPS.length} label="setup-progress" wide trackClass="h-1.5 rounded-full bg-background" />
      <View class="gap-0.5 pt-1">
        {STEPS.map((step, i) => (
          <Button
            accessibilityLabel={`step ${step.id}`}
            selected={!setupReview() && setupStep() === i}
            onPress={() => {
              setupReview.set(false);
              setupStep.set(i);
            }}
            class={`flex-row items-center gap-2.5 px-2 py-2 hover:bg-accent selected:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
          >
            <GlyphTile name={step.icon} tone={step.tone} small />
            <Text class={!setupReview() && setupStep() === i ? "min-w-0 flex-1 text-sm font-medium text-primary" : "min-w-0 flex-1 text-sm text-muted-foreground"}>{t(step.key)}</Text>
            <View class="shrink-0 flex-row items-center gap-1" accessibilityLabel={`step-state ${step.id} ${stepState(step)}`}>
              {stepState(step) === "ready" ? <Glyph name="CheckCircle2" size={GLYPH_SIZE.badge} tone="success" /> : null}
              {stepState(step) === "needs" ? <Glyph name="CircleAlert" size={GLYPH_SIZE.badge} tone="warning" /> : null}
              {stepState(step) === "optional" ? <Glyph name="Circle" size={GLYPH_SIZE.badge} tone="neutral" /> : null}
              <Text class="text-xs text-muted-foreground">{stateText(stepState(step))}</Text>
            </View>
          </Button>
        ))}
      </View>
    </View>
  );
}

function Footer() {
  const last = STEPS.length - 1;
  const step = (): StepMeta => STEPS[setupStep()];
  const blocked = (): boolean => step().required && !stepReady(step().id);
  const detail = (): string => {
    if (setupReview()) return allReady() ? t("setup.readyAll") : pendingRequiredText();
    return blocked() ? stepMissing(step().id) : "";
  };
  const detailOk = (): boolean => setupReview() && allReady();
  return (
    <View class={`shrink-0 flex-row flex-wrap items-center justify-between gap-3 border border-border bg-card px-4 py-3 ${round("card")}`}>
      <View class="min-w-0 flex-1 gap-1">
        <Text class="min-w-0 text-xs text-muted-foreground" accessibilityLabel="setup-hint">
          {fmt(t("setup.stepOf"), { n: position(), total: STEPS.length })}
        </Text>
        {detail() === "" ? null : (
          <View class="min-w-0 flex-row items-start gap-2">
            <Glyph name={detailOk() ? "CheckCircle2" : "CircleAlert"} size={GLYPH_SIZE.action} tone={detailOk() ? "success" : "warning"} />
            <Text class="min-w-0 flex-1 text-xs" style={{ color: token(detailOk() ? "success" : "warning") }} accessibilityLabel="setup-missing">
              {detail()}
            </Text>
          </View>
        )}
      </View>
      <View class="flex-row items-center gap-2">
        <Button accessibilityLabel={t("setup.skip")} onPress={skipSetup} disabled={setupBusy()} class={outline}>
          <Text class="text-sm text-foreground">{t("setup.skip")}</Text>
        </Button>
        {setupReview() || setupStep() > 0 ? (
          <Button
            accessibilityLabel={t("setup.back")}
            onPress={() => {
              if (setupReview()) setupReview.set(false);
              else setupStep.set(setupStep() - 1);
            }}
            class={outline}
          >
            <Text class="text-sm text-foreground">{t("setup.back")}</Text>
          </Button>
        ) : null}
        {setupReview() ? (
          <Button accessibilityLabel={t("setup.finishOpenProject")} onPress={finishSetup} disabled={!allReady() || setupBusy()} class={primary}>
            <Text class="text-sm text-primary-foreground">{t("setup.finishOpenProject")}</Text>
          </Button>
        ) : setupStep() < last ? (
          <Button accessibilityLabel={t("setup.continue")} onPress={() => setupStep.set(setupStep() + 1)} disabled={blocked()} class={primary}>
            <Text class="text-sm text-primary-foreground">{t("setup.continue")}</Text>
          </Button>
        ) : (
          <Button accessibilityLabel={t("setup.reviewAndFinish")} onPress={() => setupReview.set(true)} class={primary}>
            <Text class="text-sm text-primary-foreground">{t("setup.reviewAndFinish")}</Text>
          </Button>
        )}
      </View>
    </View>
  );
}

function Errors() {
  return (
    <View class="gap-2">
      {setupError() === null ? null : (
        <View class={`flex-row items-center gap-2 border border-destructive p-2 ${round("control")}`} accessibilityLabel="setup-error">
          <Glyph name="TriangleAlert" size={GLYPH_SIZE.action} tone="destructive" />
          <Text class="min-w-0 flex-1 text-sm text-destructive">{setupError() ?? ""}</Text>
        </View>
      )}
      {settingsError() === null ? null : (
        <Text class={`border border-destructive p-2 text-sm text-destructive ${round("control")}`} accessibilityLabel="settings-error">
          {`${t("notes.error")}: ${settingsError()?.message ?? ""}`}
        </Text>
      )}
    </View>
  );
}

export function Setup() {
  const at = (id: StepId): boolean => !setupReview() && STEPS[setupStep()].id === id;
  const meta = (id: StepId): StepMeta => STEPS.find((step) => step.id === id) as StepMeta;
  let firstLocalModels = true;
  effect(() => {
    const endpoint = settingStr("localEndpoint");
    const localModel = settingStr("localModel");
    const doc = settings();
    const providerModels = snapshot().providers.find((provider) => provider.id === "local")?.models ?? [];
    const revision = snapshot().revision;
    const modelsBusy = localModelsBusy();
    void endpoint;
    void localModel;
    void doc.localModels;
    void providerModels;
    void revision;
    void modelsBusy;
    untracked(() => {
      if (firstLocalModels) {
        refreshLocalModelsIfStale(true);
        firstLocalModels = false;
      } else {
        refreshLocalModelsIfStale();
      }
    });
  });
  return (
    <View class="h-full min-h-0 min-w-0 flex-1 items-center overflow-hidden" accessibilityLabel="setup">
      <View class="h-full min-h-0 w-full max-w-5xl gap-4 px-2 py-4">
        <Header />
        <View class="min-h-0 flex-1 flex-row gap-4">
          <Rail />
          <View class="min-h-0 min-w-0 flex-1 gap-3">
            <Scroll class="min-h-0 flex-1" contentClass="gap-3 pe-2 pb-2" accessibilityLabel="setup-pane">
              {setupReview() ? <Review /> : null}
              {at("preferences") ? <StepCard step={meta("preferences")}><Preferences /></StepCard> : null}
              {at("orchestrator") ? <StepCard step={meta("orchestrator")}><Orchestrator /></StepCard> : null}
              {at("specialist") ? <StepCard step={meta("specialist")}><Specialist /></StepCard> : null}
              {at("extras") ? <StepCard step={meta("extras")}><Extras /></StepCard> : null}
            </Scroll>
            <Errors />
            <Footer />
          </View>
        </View>
      </View>
    </View>
  );
}
