// Models / Providers: clear labeled sections with the provider master-detail card, direct main
// model choices, custom providers and their configuration; the selected provider's detail keeps
// its own key, model, editable base URL (when admitted) and Local engine boost.
import { cleanup, computed, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { Button, Collapsible, HoverCard, Input } from "nsh/base";
import { fmtCompact, fmtTokens } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { CommitField, SearchableSelect, isSelectOpen, modelOptions } from "../../ui/inputs";
import { EffortSelect, stableEffortLevels } from "../../ui/effort";
import { ProviderLogo } from "../../ui/provider-glyphs";
import { ActionButton, DISABLED, FOCUS, fmt, fullTip, HintBox, IconButton, InfoHint, round, scopedTrack, Tip } from "../../ui/kit";
import { CredentialRejectionPanel, CredentialSourceBadge } from "../../ui/credential";
import { Badge, ErrorBanner, SectionCard, SummaryLine, TonePanel } from "../../ui/surfaces";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap } from "../../wave4";
import {
  clearKey,
  commandCodeCredential,
  credentialBlocksModel,
  credentialInPlaceMessage,
  credentialSourceText,
  credentialStateText,
  credentialStatusTip,
  isCommandCodeProvider,
  isOpenCodeProvider,
  keyDraft,
  localModelSelection,
  modelContextFor,
  modelDraft,
  modelEffortsFor,
  modelEffortsEntry,
  modelFree,
  modelMaxOutputFor,
  modelOffered,
  opencodeCliReady,
  MODEL_MAX_CHARS,
  pairForDisplay,
  pairModelValid,
  providerBusy,
  providerCredentialRejected,
  providerError,
  providerId,
  providerOpenCatalog,
  providerAvailable,
  providerKeySaved,
  registerFieldFocus,
  saveDefault,
  saveSettings,
  selectProvider,
  setKey,
  settingStr,
  settingsError,
  t,
  unregisterFieldFocus,
} from "../../store";
import { builtinProviders, currentProvider, settings, snapshot } from "./models-state";
import { quotaProbe } from "../../system-probes";
import type { Provider } from "../../types";
import { LocalBoost, YourProviders, record } from "./ModelsExtras";
import { MainModels } from "./MainModels";

const WIDE_MASTER_DETAIL_MIN = 680;

/** OpenCode paid models always need a Console key; its free models use the installed CLI instead. */
const isOpenCode = (p: Provider): boolean => isOpenCodeProvider(p.id);
const isCommandCode = (p: Provider): boolean => isCommandCodeProvider(p.id);

const keyStatusText = (p: Provider): string => {
  if (providerCredentialRejected(p)) return t("credentials.state.rejected");
  if (isCommandCode(p)) return commandCodeCredential(p) ? t("common.ready") : t("commandcode.credentialMissing");
  if (p.hasKey === true) return t("providers.keySaved");
  return p.keyRequired || isOpenCode(p) ? t("providers.keyMissing") : t("providers.keyNotRequired");
};

const keyStatusTone = (p: Provider): "success" | "warning" | "neutral" => {
  if (providerCredentialRejected(p)) return "warning";
  if (isCommandCode(p)) return commandCodeCredential(p) ? "success" : "warning";
  return p.hasKey === true ? "success" : p.keyRequired || isOpenCode(p) ? "warning" : "neutral";
};

const statusDotClass = (p: Provider): string => {
  if (providerCredentialRejected(p)) return "bg-warning";
  if (isOpenCode(p)) return providerAvailable(p) || opencodeCliReady(p) || p.hasKey === true ? "bg-success" : "bg-warning";
  if (isCommandCode(p)) return commandCodeCredential(p) && providerAvailable(p) ? "bg-success" : "bg-warning";
  return p.hasKey === true ? "bg-success" : p.keyRequired ? "bg-warning" : "bg-muted-foreground/50";
};

const withSourceTip = (base: string, p: Provider): string => {
  if (providerCredentialRejected(p)) return credentialStatusTip(p) || t("providers.rejectedHint");
  const source = credentialStatusTip(p);
  if (source === "") return base;
  return base === "" ? source : `${base} · ${source}`;
};

/** What the provider's status dot means, shown in a `Tip`. */
const statusTipText = (p: Provider): string => {
  if (isOpenCode(p)) return withSourceTip(opencodeCliReady(p) ? t("opencode.cliTip") : t("opencode.cliMissingHint"), p);
  if (isCommandCode(p)) return withSourceTip(commandCodeCredential(p) ? t("commandcode.keyTip") : t("commandcode.credentialHint"), p);
  return withSourceTip(
    p.hasKey === true ? t("providers.keySaved") : p.keyRequired ? t("providers.keyMissing") : t("providers.keyNotRequired"),
    p,
  );
};

const statusBadgeTip = (p: Provider): string => {
  if (providerCredentialRejected(p)) return credentialStatusTip(p) || t("providers.rejectedHint");
  const base = isOpenCode(p) ? t("opencode.consoleKeyTip") : isCommandCode(p) ? t("commandcode.keyTip") : "";
  return withSourceTip(base, p);
};

const HTTP_URL = /^https?:\/\/\S+$/i;

const endpointOf = (p: Provider): string => {
  if (p.id === "local") {
    const endpoint = settingStr("localEndpoint").trim();
    if (endpoint !== "") return endpoint;
  }
  const saved = record("baseUrls")[p.id];
  const url = typeof saved === "string" && saved.trim() !== "" ? saved.trim() : p.baseUrl.trim();
  return url;
};

/** The provider's real model catalog: snapshot rows plus the latest `ada.provider.models` reply. */
const catalogModelsOf = (prov: Provider | null): string[] => {
  if (prov === null) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  const add = (raw: string): void => {
    const id = raw.trim();
    if (id === "" || seen.has(id)) return;
    seen.add(id);
    out.push(id);
  };
  for (const model of prov.models ?? []) if (modelOffered(prov, model)) add(model);
  for (const model of providerModelsMap()[prov.id] ?? []) if (modelOffered(prov, model)) add(model);
  return out;
};

/**
 * Saving the default needs an available provider and an offered model: an open catalog accepts a
 * bounded typed id, a closed provider only accepts a model from its real advertised catalog.
 */
const canSaveSelection = (prov: Provider | null, model: string): boolean => {
  if (prov === null) return false;
  const chosen = model.trim();
  if (chosen === "" || chosen.length > MODEL_MAX_CHARS || !modelOffered(prov, chosen)) return false;
  if (providerCredentialRejected(prov)) {
    if (credentialBlocksModel(prov, chosen)) return false;
  } else if (!providerAvailable(prov)) {
    return false;
  }
  if (providerOpenCatalog(prov.id)) return pairModelValid(prov.id, chosen);
  return catalogModelsOf(prov).includes(chosen);
};

const saveSelectionHint = (prov: Provider | null, model: string = modelDraft()): string => {
  if (prov === null) return "";
  const chosen = model.trim();
  if (providerCredentialRejected(prov)) {
    if (credentialBlocksModel(prov, chosen)) {
      return credentialInPlaceMessage(prov) || t("providers.rejectedHint");
    }
    return t("providers.saveModelHint");
  }
  if (isOpenCode(prov)) {
    const cli = opencodeCliReady(prov);
    const key = prov.hasKey === true;
    if (chosen !== "") {
      if (modelFree(prov.id, chosen) && !cli) return t("opencode.cliMissingHint");
      if (!modelFree(prov.id, chosen) && !key) return t("opencode.keyMissingHint");
    }
    if (!cli && !key) return t("opencode.noAccessHint");
    if (!providerAvailable(prov)) return t("providers.saveUnavailableHint");
    return t("providers.saveModelHint");
  }
  if (isCommandCode(prov) && (!commandCodeCredential(prov) || !providerAvailable(prov))) {
    return t("commandcode.credentialHint");
  }
  if (!providerAvailable(prov)) return t("providers.saveUnavailableHint");
  return t("providers.saveModelHint");
};

/** A provider failure next to the control that caused it. */
function ProviderError(props: { actions: string[] }) {
  return (
    <View>
      {providerError() === null || !props.actions.includes(providerError()?.action ?? "") ? null : (
        <TonePanel tone="destructive" icon="TriangleAlert" label="provider-error">
          <Text class="text-sm text-foreground">{providerError()?.message ?? ""}</Text>
        </TonePanel>
      )}
    </View>
  );
}

/** Guided API key configuration block with explicit label and non-intrusive keyless state. */
function InlineKeyForm(props: { provider: () => Provider; tracked?: boolean }) {
  const track = scopedTrack();
  const usable = () => snapshot().keyringStatus.available;
  const prov = props.provider;
  let keyFocus: (() => void) | null = null;
  cleanup(() => {
    unregisterFieldFocus("key", keyFocus);
    keyFocus = null;
  });
  return (
    <View
      class="min-w-0 gap-1.5"
      accessibilityLabel="key-form"
      ref={props.tracked === false ? undefined : track("models:key")}
    >
      <View class="flex-row flex-wrap items-center gap-2">
        <Text class="text-xs font-medium text-foreground">{t("providers.apiKey")}</Text>
        {isOpenCode(prov()) ? <InfoHint label={t("providers.apiKey")} text={credentialStatusTip(prov()) || t("opencode.consoleKeyTip")} /> : null}
        {isCommandCode(prov()) ? <InfoHint label={t("providers.apiKey")} text={credentialStatusTip(prov()) || t("commandcode.keyTip")} /> : null}
        {prov().keyRequired || isOpenCode(prov()) ? null : (
          <View class={`flex-row items-center gap-1.5 border border-border/60 bg-background/40 px-2 py-0.5 ${round("chip")}`}>
            <Glyph name="Check" size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="text-xs text-muted-foreground">{t("providers.keyNotRequired")}</Text>
          </View>
        )}
      </View>
      <CredentialRejectionPanel provider={prov} label={`credential-rejected-panel ${prov().id}`} />
      <View class="flex-row flex-wrap items-center gap-2">
        <Input
          accessibilityLabel={t("providers.apiKey")}
          ref={(node) => {
            const focus = () => node.focus();
            keyFocus = focus;
            registerFieldFocus("key", focus);
          }}
          masked
          autoCorrect={false}
          autoCapitalize="none"
          value={keyDraft()}
          onChange={(e) => keyDraft.set(e.value)}
          onSubmit={setKey}
          placeholder={
            prov().keyPlaceholder === ""
              ? prov().keyRequired || isOpenCode(prov())
                ? t("providers.apiKey")
                : t("setup.optional")
              : prov().keyPlaceholder
          }
          class={`h-8 min-w-36 flex-1 border border-border/80 bg-input px-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
        />
        <ActionButton
          small
          primary
          icon="KeyRound"
          label={providerBusy() === "ada.provider.key.set" ? t("settings.saving") : t("common.save")}
          accessibilityLabel="Set key"
          disabled={providerBusy() !== null || !usable()}
          onPress={setKey}
        />
        <ActionButton
          small
          icon="Trash2"
          label={providerBusy() === "ada.provider.key.clear" ? t("settings.saving") : t("providers.clearKey")}
          accessibilityLabel={t("providers.clearKey")}
          disabled={providerBusy() !== null || !usable()}
          onPress={clearKey}
        />
      </View>
      <ProviderError actions={["ada.provider.key.set", "ada.provider.key.clear"]} />
    </View>
  );
}

/** Guided default model block with explicit label, catalog selector/input, refresh, and save action. */
function InlineModelSelection(props: { tracked?: boolean }) {
  const track = scopedTrack();
  const p = currentProvider;
  const hidden = (): string[] => (settings().hiddenModels as string[]) ?? [];
  const catalogModels = (): string[] => catalogModelsOf(p());
  const guardedDraft = (): string => pairForDisplay(p()?.id ?? "", modelDraft()).model;
  const visibleModels = computed(
    () => modelOptions([catalogModels().filter((m) => !hidden().includes(`${p()?.id}|${m}`) || m === guardedDraft())], guardedDraft() !== "" ? guardedDraft() : undefined),
    { equals: (a, b) => a.length === b.length && a.every((item, i) => item.value === b[i]?.value && item.label === b[i]?.label) },
  );
  effect(() => {
    const prov = p();
    const draft = modelDraft();
    const valid = draft === "" || (prov !== null && pairModelValid(prov.id, draft));
    untracked(() => {
      if (prov !== null && draft !== "" && !valid) modelDraft.set("");
    });
  });
  const busyModels = () => (p() ? providerModelsBusy()[p()!.id] === true : false);
  const modelsErr = () => (p() ? providerModelsError()[p()!.id] ?? null : null);
  const saving = () => providerBusy() === "ada.settings.provider.set";
  const detect = (prov: Provider) => {
    if (providerModelsBusy()[prov.id] === true) return;
    const endpoint = endpointOf(prov);
    if (prov.id === "local") {
      if (endpoint === "") {
        providerModelsError.set({ ...providerModelsError(), [prov.id]: t("providers.endpointMissing") });
        return;
      }
      if (!HTTP_URL.test(endpoint)) {
        providerModelsError.set({ ...providerModelsError(), [prov.id]: t("integrations.local.problem.endpoint") });
        return;
      }
    }
    fetchProviderModels(prov.id, endpoint || undefined);
  };
  let keyNonce = providerKeySaved()?.nonce ?? 0;
  effect(() => {
    const event = providerKeySaved();
    untracked(() => {
      if (event === null || event.nonce === keyNonce) return;
      keyNonce = event.nonce;
      const prov = p();
      if (prov === null || prov.id !== event.provider || (!prov.keyRequired && !isOpenCode(prov))) return;
      detect(prov);
    });
  });
  const changed = () => providerId() !== snapshot().selectedProvider || guardedDraft() !== snapshot().selectedModel;
  const canSave = (): boolean => canSaveSelection(p(), modelDraft());
  const saveHint = (): string => saveSelectionHint(p(), modelDraft());
  return (
    <View
      class="min-w-0 gap-1.5"
      accessibilityLabel="default-selection"
      ref={props.tracked === false ? undefined : track("models:default")}
    >
      <Text class="text-xs font-medium text-foreground">{t("settings.model")}</Text>
      <View class="min-w-0 flex-row flex-wrap items-center gap-2">
        <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <SearchableSelect
              compact
              openKey="provider-catalog-model"
              label={t("settings.model")}
              value={guardedDraft()}
              placeholder={guardedDraft() || t("integrations.local.noModel")}
              options={visibleModels()}
              onOpen={() => {
                const prov = p();
                if (prov !== null) detect(prov);
              }}
              onChange={(next) => {
                modelDraft.set(next);
                const prov = p();
                if (prov !== null) detect(prov);
              }}
            />
          </View>
          <IconButton
            icon="RefreshCw"
            label={`provider-load-models-${p()?.id ?? ""}`}
            hint={t("providers.loadModels")}
            disabled={busyModels() || p() === null}
            onPress={() => {
              const prov = p();
              if (prov !== null) detect(prov);
            }}
            boxClass="size-8"
          />
        </View>
        {changed() || saving() ? (
          <ActionButton
            small
            primary
            icon="Check"
            label={saving() ? t("settings.saving") : t("providers.use")}
            accessibilityLabel="Save as default"
            hint={canSave() ? undefined : saveHint()}
            disabled={providerBusy() !== null || !canSave()}
            onPress={saveDefault}
          />
        ) : null}
      </View>
      {p() !== null && !canSave() ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel="save-default-hint">
          {saveHint()}
        </Text>
      ) : null}
      {busyModels() ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel="models-busy">
          {t("integrations.local.working")}
        </Text>
      ) : null}
      {modelsErr() ? <ErrorBanner text={modelsErr()!} compact label="models-error" /> : null}
      <ProviderError actions={["ada.settings.provider.set"]} />
    </View>
  );
}

/** Reasoning effort selector when the active provider/model declares real level metadata. */
function InlineEffortSelection(props: { provider: () => Provider; active: () => boolean }) {
  const p = props.provider;
  const model = (): string => {
    const prov = p();
    const draft = pairForDisplay(prov.id, modelDraft()).model;
    if (prov.id === "local") return draft || localModelSelection();
    return draft;
  };
  const levels = stableEffortLevels(
    "provider-effort",
    () => p().id,
    model,
    () => modelEffortsFor(p().id, model()),
    true,
  );
  const current = (): string => settingStr("orchestratorEffort") || "default";
  return (
    <>
      {props.active() && (levels().length > 0 || isSelectOpen("provider-effort")) ? (
        <View class="min-w-0 gap-1.5" accessibilityLabel="provider-effort">
          <Text class="text-xs font-medium text-foreground">{t("settings.effort")}</Text>
          <View class="min-w-0 w-56 max-w-full">
            <EffortSelect
              label="provider-effort"
              value={current()}
              levels={levels()}
              includeDefault
              choiceLabel={(value) => `provider-effort ${value}`}
              onChange={(next) => saveSettings({ orchestratorEffort: next })}
              triggerClass="w-full"
            />
          </View>
        </View>
      ) : props.active() ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel="provider-effort-hint">
          {t("providers.noEfforts")}
        </Text>
      ) : null}
    </>
  );
}

/** Subtle technical metadata line at the foot of a provider's detail view with a HoverCard breakdown. */
function ProviderMetaFooter(props: { provider: () => Provider }) {
  const p = props.provider;
  const selectedModel = (): string => {
    const prov = p();
    const draft = pairForDisplay(prov.id, modelDraft()).model;
    if (prov.id === "local") return draft || localModelSelection();
    return draft;
  };
  const endpointText = () => endpointOf(p()) || t("providers.endpointMissing");
  const contextText = () => {
    const tokens = modelContextFor(p().id, selectedModel());
    return tokens === null ? "—" : `${fmtTokens(tokens)} ctx`;
  };
  const maxOutputValue = (): number | null => modelMaxOutputFor(p().id, selectedModel());
  const maxOutputText = (): string | null => {
    const value = maxOutputValue();
    return value === null ? null : fmt(t("models.maxOutput"), { value: fmtCompact(value) });
  };
  const summaryText = (): string => {
    const maxOut = maxOutputText();
    return `${endpointText()} · ${contextText()}${maxOut === null ? "" : ` · ${maxOut}`}`;
  };
  const effortsText = () => {
    const levels = modelEffortsEntry(p().id, selectedModel());
    if (levels === null) return "—";
    return levels.length === 0 ? t("providers.noEfforts") : levels.join(", ");
  };
  const credentialSummary = (): string => {
    const prov = p();
    const source = credentialSourceText(prov.credentialSource) || t("credentials.source.none");
    const state = credentialStateText(prov.credentialState);
    return state === "" ? source : `${source} · ${state}`;
  };
  const quotaText = (): string | null => {
    const row = quotaProbe()?.find((q) => q.provider === p().id);
    if (!row) return null;
    if (row.error) return row.error;
    const first = row.groups[0]?.windows[0];
    return first ? `${first.window}: ${Math.round(first.remaining * 100)}%` : null;
  };
  return (
    <View class="border-t border-border/50 pt-3">
      <HoverCard
        openDelay={450}
        closeDelay={200}
        placement="top"
        align="start"
        popupClass={`w-80 border border-border bg-popover p-3 shadow-md ${round("card")}`}
        trigger={
          <View focusable tooltip={<HintBox text={summaryText()} wide />} class={`min-h-6 min-w-0 max-w-full flex-row items-center gap-1.5 py-0.5 hover:bg-accent/40 ${FOCUS} ${round("chip")}`}>
            <Glyph name="Info" size={GLYPH_SIZE.badge} tone="neutral" />
            <Text
              class="line-clamp-1 min-w-0 flex-1 font-mono text-xs text-muted-foreground"
              accessibilityLabel={`endpoint ${p().id}`}
            >
              {summaryText()}
            </Text>
          </View>
        }
      >
        <View class="gap-1.5">
          <SummaryLine label={t("settings.baseUrl")} value={endpointText()} />
          {p().credentialSource === undefined && p().credentialState === undefined ? null : (
            <SummaryLine label={t("credentials.source.title")} value={credentialSummary()} />
          )}
          <SummaryLine label={t("integrations.local.context")} value={contextText()} />
          {maxOutputValue() === null ? null : (
            <SummaryLine label={t("providers.maxOutput")} value={fmtCompact(maxOutputValue() ?? 0)} />
          )}
          <SummaryLine label={t("settings.effort")} value={effortsText()} />
          {isOpenCode(p()) ? (
            <SummaryLine
              label={t("opencode.cliRoute")}
              value={opencodeCliReady(p()) ? t("opencode.cliReady") : t("opencode.cliMissing")}
            />
          ) : null}
          {isCommandCode(p()) ? (
            <SummaryLine
              label={t("providers.apiKey")}
              value={
                providerCredentialRejected(p())
                  ? t("credentials.state.rejected")
                  : commandCodeCredential(p())
                    ? t("common.ready")
                    : t("commandcode.credentialMissing")
              }
            />
          ) : null}
          {quotaText() === null ? null : <SummaryLine label={t("usage.quotas")} value={quotaText()!} />}
        </View>
      </HoverCard>
    </View>
  );
}

/** Editable base URL for a provider that admits one (not the fixed catalog providers). */
function InlineBaseUrl(props: { provider: () => Provider }) {
  const p = props.provider;
  const saved = () => record("baseUrls")[p().id];
  return (
    <View class="min-w-0 gap-1.5" accessibilityLabel={`provider-base-url ${p().id}`}>
      <Text class="text-xs font-medium text-foreground">{t("settings.baseUrl")}</Text>
      <View class="flex-row flex-wrap items-center gap-2">
        <CommitField
          label={fmt(t("smBaseUrlOf"), { name: p().label })}
          value={typeof saved() === "string" ? (saved() as string) : p().baseUrl}
          placeholder={p().baseUrl}
          width="w-64"
          validate={(text) => (text === "" || HTTP_URL.test(text) ? null : t("integrations.local.problem.endpoint"))}
          onCommit={(text) => saveSettings({ baseUrls: { ...record("baseUrls"), [p().id]: text } })}
        />
      </View>
      {settingsError() !== null && settingsError()?.field === "baseUrls" ? (
        <TonePanel tone="destructive" icon="TriangleAlert" label="base-urls-error">
          <Text class="text-sm text-foreground">{settingsError()?.message ?? ""}</Text>
        </TonePanel>
      ) : null}
    </View>
  );
}

/** Inline configuration block shared with custom providers in `YourProviders`. */
function InlineProviderConfig(props: { provider: Provider }) {
  const getProvider = () => props.provider;
  return (
    <View
      class="min-w-0 gap-4 border-t border-border/60 bg-background/40 px-5 py-4"
      accessibilityLabel={`provider-inline ${props.provider.id}`}
    >
      <InlineKeyForm provider={getProvider} tracked={false} />
      <InlineModelSelection tracked={false} />
      <ProviderMetaFooter provider={getProvider} />
    </View>
  );
}

/** Single-line scannable row in the Master provider index. */
function ProviderIndexRow(props: { provider: Provider }) {
  const track = scopedTrack();
  const p = props.provider;
  const selected = () => providerId() === p.id;
  const active = () => snapshot().selectedProvider === p.id;
  return (
    <Button
      accessibilityLabel={`provider-row ${p.id}`}
      ref={track(`models:row:${p.id}`)}
      selected={selected()}
      onPress={() => selectProvider(p.id)}
      class={`min-h-8 w-full min-w-0 flex-row items-center gap-2 overflow-hidden px-2.5 py-2 text-start ${
        selected() ? "bg-primary/10" : "hover:bg-accent/60"
      } ${FOCUS} ${DISABLED} ${round("control")}`}
    >
      <ProviderLogo provider={p.id} size={GLYPH_SIZE.logo} tone="neutral" />
      <Tip tip={fullTip(statusTipText(p))} class="shrink-0">
        <View class={`size-2 shrink-0 rounded-full ${statusDotClass(p)}`} />
      </Tip>
      <Text
        accessibilityLabel={`provider-name ${p.id}`}
        class={`min-w-0 flex-1 truncate text-xs ${selected() ? "font-semibold text-foreground" : "font-medium text-foreground"}`}
      >
        {p.label}
      </Text>
      {active() ? <Badge tone="primary" text={t("providers.inUse")} label={`in-use ${p.id}`} /> : null}
    </Button>
  );
}

/** Guided detail pane for the currently selected provider (reacts to `currentProvider()`). */
function ProviderDetailPane() {
  const prov = currentProvider;
  const active = () => {
    const p = prov();
    return p !== null && snapshot().selectedProvider === p.id;
  };
  const canUse = (): boolean => {
    const p = prov();
    return p !== null && canSaveSelection(p, modelDraft());
  };
  return (
    <View class="min-w-0 flex-1">
      {prov() === null ? (
        <View class="min-w-0 flex-1 justify-center p-6">
          <Text class="text-sm text-muted-foreground">{t("providers.noModels")}</Text>
        </View>
      ) : (
        <View class="min-w-0 flex-1 gap-4 p-5" accessibilityLabel={`provider-inline ${prov()!.id}`}>
          <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border/60 pb-3.5">
            <View
              class="min-w-0 flex-1 flex-row flex-wrap items-center gap-2"
              accessibilityLabel={`provider-head ${prov()!.id}`}
            >
              <Text class="min-w-0 max-w-full truncate text-base font-semibold text-foreground">{prov()!.label}</Text>
              {prov()!.credentialSource === undefined && prov()!.credentialState === undefined ? null : (
                <CredentialSourceBadge provider={() => prov()!} label={`credential-source ${prov()!.id}`} />
              )}
              <Tip tip={statusBadgeTip(prov()!) === "" ? undefined : fullTip(statusBadgeTip(prov()!))}>
                <Badge tone={keyStatusTone(prov()!)} text={keyStatusText(prov()!)} label={`key-badge ${prov()!.id}`} />
              </Tip>
              {isOpenCode(prov()!) ? (
                <Tip tip={fullTip(opencodeCliReady(prov()!) ? t("opencode.cliTip") : t("opencode.cliMissingHint"))}>
                  <Badge
                    tone={opencodeCliReady(prov()!) ? "ok" : "warn"}
                    text={opencodeCliReady(prov()!) ? t("opencode.cliReady") : t("opencode.cliMissing")}
                    label={`cli-badge ${prov()!.id}`}
                    icon="Terminal"
                  />
                </Tip>
              ) : null}
            </View>
            <View class="shrink-0" accessibilityLabel={`provider-action ${prov()!.id}`}>
              {active() ? (
                <Badge tone="primary" text={t("providers.inUse")} label={`detail-in-use ${prov()!.id}`} />
              ) : (
                <ActionButton
                  small
                  primary
                  icon="Check"
                  label={t("providers.use")}
                  accessibilityLabel={`use ${prov()!.id}`}
                  hint={canUse() ? undefined : saveSelectionHint(prov(), modelDraft())}
                  disabled={providerBusy() !== null || !canUse()}
                  onPress={() => {
                    const p = prov();
                    if (p === null) return;
                    selectProvider(p.id);
                    saveDefault();
                  }}
                />
              )}
            </View>
          </View>
          <InlineKeyForm provider={() => prov()!} />
          <InlineModelSelection />
          {prov()!.editableBaseUrl && prov()!.id !== "local" && !prov()!.id.startsWith("custom:") ? (
            <InlineBaseUrl provider={() => prov()!} />
          ) : null}
          <InlineEffortSelection provider={() => prov()!} active={active} />
          {prov()!.id === "local" ? <LocalBoost /> : null}
          <ProviderMetaFooter provider={() => prov()!} />
        </View>
      )}
    </View>
  );
}

export function Models() {
  const track = scopedTrack();
  const moreOpen = signal(false);
  const customCollapsed = signal(true);
  const containerWidth = signal(800);
  const wide = (): boolean => containerWidth() >= WIDE_MASTER_DETAIL_MIN;
  // Providers with a model list (or already configured) stay in the main index; the rest wait
  // under "More providers" in the snapshot's own order, never reordered by settings or key state.
  const inMainIndex = (p: Provider): boolean =>
    p.models.length > 0 || p.defaultModel !== "" || p.hasKey === true || !p.keyRequired ||
    isOpenCode(p) || isCommandCode(p) || p.credentialState === "rejected" || snapshot().selectedProvider === p.id;
  const featuredProviders = computed(() => builtinProviders().filter(inMainIndex));
  const moreProviders = computed(() => builtinProviders().filter((p) => !inMainIndex(p)));
  const activeSummary = () => {
    const pair = pairForDisplay(snapshot().selectedProvider, snapshot().selectedModel);
    return `${pair.provider || "—"} / ${pair.model === "" ? t("integrations.local.noModel") : pair.model}`;
  };
  const selectedRow = (): Provider | undefined =>
    snapshot().providers.find((p) => p.id === snapshot().selectedProvider);
  const activeSummaryTip = (): string => {
    const summary = activeSummary();
    const row = selectedRow();
    const tip = row === undefined ? "" : credentialStatusTip(row);
    return tip === "" ? summary : `${summary} · ${tip}`;
  };
  return (
    <View class="min-h-0 min-w-0 flex-1 gap-4" accessibilityLabel="section-models" ref={track("models:root")}>
      <Scroll
        class="min-h-0 min-w-0 flex-1"
        contentClass="w-full min-w-0 gap-5 pe-2 pb-8"
        accessibilityLabel="models-scroll"
        ref={track("models:body")}
      >
        <View class="flex-row flex-wrap items-center justify-between gap-3" accessibilityLabel="providers-header">
          <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-2" ref={track("models:title")}>
            <Text class="line-clamp-1 min-w-0 text-base font-semibold text-foreground">{t("settings.tab.providers")}</Text>
            <InfoHint label={t("settings.tab.providers")} text={t("providers.builtinInfo")} />
          </View>
          <Tip tip={fullTip(activeSummaryTip())} class="min-w-0 max-w-full">
            <Badge tone="primary" text={activeSummary()} label="saved-default" truncate />
          </Tip>
        </View>
        <View class="min-w-0 gap-5">
          <MainModels />
          <SectionCard title={t("providers.builtin")} icon="cpu" info={t("providers.builtinInfo")}>
            <View
              accessibilityLabel="provider-catalog"
              ref={track("models:catalog")}
              onLayout={(event) => containerWidth.set(Math.round(event.bounds.size.width))}
              class="min-w-0 overflow-hidden"
            >
              <View class={`min-w-0 ${wide() ? "flex-row items-stretch" : "flex-col"}`}>
                <View
                  accessibilityLabel="provider-index"
                  class={
                    wide()
                      ? "w-64 shrink-0 min-w-0 gap-1.5 overflow-hidden border-r border-border/60 bg-background/30 p-4"
                      : "w-full min-w-0 gap-1.5 overflow-hidden border-b border-border/60 bg-background/30 p-4"
                  }
                >
                  {builtinProviders().length === 0 ? (
                    <Text class="px-2.5 py-2 text-xs text-muted-foreground">{t("providers.noModels")}</Text>
                  ) : null}
                  {featuredProviders().map((p) => (
                    <ProviderIndexRow provider={p} />
                  ))}
                  {moreProviders().length > 0 ? (
                    <Collapsible
                      open={moreOpen()}
                      reveal
                      class={featuredProviders().length > 0 ? "mt-1 border-t border-border/50 pt-1" : ""}
                      content={
                        <View class="min-w-0 gap-1 pt-1" accessibilityLabel="more-providers-list">
                          {moreProviders().map((p) => (
                            <ProviderIndexRow provider={p} />
                          ))}
                        </View>
                      }
                    >
                      <Button
                        accessibilityLabel="more-providers-toggle"
                        selected={moreOpen()}
                        onPress={() => moreOpen.set(!moreOpen())}
                        class={`w-full flex-row items-center justify-between gap-2 px-2.5 py-2 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED} ${round("control")}`}
                      >
                        <View class="flex-row items-center gap-2">
                          <Glyph name={moreOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
                          <Text class="text-xs font-medium text-foreground">{t("providers.more")}</Text>
                        </View>
                        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{String(moreProviders().length)}</Text>
                      </Button>
                    </Collapsible>
                  ) : null}
                </View>
                <ProviderDetailPane />
              </View>
            </View>
          </SectionCard>
          <View class="min-w-0" accessibilityLabel="models-extras" ref={track("models:extras")}>
            <YourProviders
              expandedId={() => (providerId().startsWith("custom:") && !customCollapsed() ? providerId() : null)}
              onToggleExpand={(id) => {
                if (providerId() === id && !customCollapsed()) {
                  customCollapsed.set(true);
                  return;
                }
                selectProvider(id);
                customCollapsed.set(false);
              }}
              renderInline={(id) => {
                const snap = snapshot().providers.find((p) => p.id === id);
                return snap ? <InlineProviderConfig provider={snap} /> : <View />;
              }}
            />
          </View>
        </View>
      </Scroll>
    </View>
  );
}
