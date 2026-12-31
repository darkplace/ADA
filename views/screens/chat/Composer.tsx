import { computed, cleanup, effect, Image, signal, Text, token, untracked, View } from "nsh";
import { Button, Command, Input, Popover, type CommandEntry, type CommandGroup, type CommandItem } from "nsh/base";
import {
  applyComposerSeed,
  cancelChat,
  chatError,
  clearComposer,
  composerDraft,
  composerSeed,
  composerAttachments,
  composerMedia,
  currentProject,
  LARGE_PASTE_THRESHOLD,
  mediaUrlOf,
  pickAttachments,
  removeAttachment,
  removeMedia,
  saveLargePaste,
  composerText,
  currentTask,
  effortOf,
  isTurning,
  registerComposerSend,
  sendChat,
  setOrchestratorEffort,
} from "../../chat";
import { fmtBytes, fmtCompact } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import {
  commandCodeCredential,
  credentialBlocksModel,
  credentialSendMessage,
  credentialStatusTip,
  hiddenModels,
  isCommandCodeProvider,
  isOpenCodeProvider,
  lang,
  modelCaps,
  modelContextFor,
  modelEffortsFor,
  modelFavorites,
  modelFree,
  modelKey,
  modelMaxOutputFor,
  modelOffered,
  modelPrefsRevision,
  modelRecents,
  modelRouteFor,
  opencodeCliReady,
  pairForDisplay,
  pendingAgent,
  providerCredentialRejected,
  providerModelsFreeMap,
  providerOpenCatalog,
  providerReady,
  rememberModel,
  selectedTaskId,
  settingBool,
  settings,
  snapshot,
  t,
  toggleModelFavorite,
  toggleModelHidden,
} from "../../store";
import { setTaskAgent } from "../../taskview";
import type { Provider } from "../../types";
import { centerWidth } from "../../panels";
import { DISABLED, FOCUS, IconButton, fmt, fullTip, Tip, round, scopedFit } from "../../ui/kit";
import { isSelectOpen } from "../../ui/inputs";
import { EffortSelect, effortLabel, effortLevels, resolveEffort, stableEffortLevels } from "../../ui/effort";
import { ModelLogo, ProviderLogo } from "../../ui/provider-glyphs";
import { ErrorBanner } from "../../ui/surfaces";
import { fetchProviderModels, providerModelsMap } from "../../wave4";
import { TurnStatus } from "./TurnStatus";

/**
 * A model id as a single readable line: the catalog id's last segment, words capitalized
 * generically. No brand or model names are known here; the snapshot's id is the only source.
 */
function modelLabel(model: string): string {
  const tail = model.split("/").pop() ?? model;
  return tail
    .split(/[-_\s]+/)
    .filter((word) => word !== "")
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join(" ");
}

/** The choice behind a Command item: a catalog model, the custom id, or a provider group header. */
type PickerChoice =
  | { kind: "model"; provider: string; providerLabel: string; model: string }
  | { kind: "custom"; provider: string; model: string }
  | { kind: "provider"; id: string }
  | { kind: "noModels"; providerId: string; providerLabel: string };

/** A provider section for the group header: its label, visible model count, availability and tip. */
type ProviderSection = {
  id: string;
  label: string;
  count: number;
  ready: boolean;
  tip: string;
};

type PickerCatalog = {
  items: CommandItem[];
  choices: Record<string, PickerChoice>;
  providers: ProviderSection[];
  favoritesCount: number;
  recentsCount: number;
};

let catalogKey: unknown[] = [];
let catalogCache: PickerCatalog | null = null;

let openAgentPickerFn: (() => void) | null = null;

/** Ctrl/Cmd+Shift+M: opens or toggles the model selector in the task composer. */
export function openComposerModelPicker(): void {
  openAgentPickerFn?.();
}

let composerInput: { focus(): void } | null = null;

/** Gives the keyboard focus to the open task's composer (the header's Answer action). */
export function focusTaskComposer(): void {
  composerInput?.focus();
}

const providerModelsOf = (provider: Provider, detected: readonly string[]): string[] => {
  const combined = [...provider.models, ...detected.filter((model) => !provider.models.includes(model))];
  const models = combined.filter((model) => modelOffered(provider, model));
  if (models.length > 0) return models;
  return provider.defaultModel === "" || !modelOffered(provider, provider.defaultModel) ? [] : [provider.defaultModel];
};

/** A provider's credential source as a Tip suffix, without repeating itself. */
function withCredentialSource(base: string, provider: Provider): string {
  const tip = credentialStatusTip(provider);
  if (tip === "") return base;
  return base === "" ? tip : `${base} · ${tip}`;
}

/** The short explanation behind a provider's status dot: installed CLI, credentials or availability. */
function providerStatusTip(provider: Provider): string {
  if (providerCredentialRejected(provider)) {
    return credentialStatusTip(provider) || t("providers.rejectedHint");
  }
  if (isOpenCodeProvider(provider.id)) {
    return withCredentialSource(
      opencodeCliReady(provider) ? t("opencode.cliTip") : t("opencode.cliMissingHint"),
      provider,
    );
  }
  if (isCommandCodeProvider(provider.id)) {
    return withCredentialSource(
      provider.available === true && commandCodeCredential(provider) ? t("commandcode.keyTip") : t("commandcode.credentialHint"),
      provider,
    );
  }
  return withCredentialSource(
    providerReady(provider) ? t("models.providerReady") : t("models.providerUnavailable"),
    provider,
  );
}

const itemId = (kind: string, provider: string, model: string): string => `${kind}\u0000${provider}\u0000${model}`;
const noModelsItemId = (provider: string): string => `noModels\u0000${provider}\u0000`;
const providerItemId = (provider: string): string => `provider\u0000${provider}\u0000`;

/** Whether a provider's group is expanded on an empty query: only the active provider by default. */
function providerExpanded(
  id: string,
  currentProvider: string,
  overrides: Record<string, boolean> | null,
): boolean {
  return overrides === null ? id === currentProvider : overrides[id] === true;
}

/**
 * Builds the Command catalog from the snapshot and user preferences: Favorites, Recents and one
 * collapsible section per provider with the empty query (only the active provider expanded unless
 * the person opened another, each section led by an interactive header item); with a query every
 * provider's models show (groups expanded, Command filters them natively by label and keywords)
 * plus the custom-model row when the typed id is unknown.
 */
function buildPickerCatalog(
  query: string,
  showHidden: boolean,
  favorites: string[],
  recents: string[],
  hidden: string[],
  revision: number,
  active: string,
  currentProvider: string,
  expandedOverrides: Record<string, boolean> | null,
): PickerCatalog {
  const providers = snapshot().providers;
  const activeProviderRow = providers.find((provider) => provider.id === currentProvider) ?? null;
  const detected = providerModelsMap();
  const key: unknown[] = [
    providers, detected, favorites, recents, hidden, revision, showHidden, query, lang(), active,
    currentProvider, expandedOverrides, snapshot().modelFree, snapshot().modelRoutes, snapshot().modelCaps,
    snapshot().modelContexts, providerModelsFreeMap(),
  ];
  if (catalogCache !== null && key.length === catalogKey.length && key.every((part, index) => part === catalogKey[index])) {
    return catalogCache;
  }

  const shown = (id: string): boolean => showHidden || id === active || !hidden.includes(id);
  const refs = new Map<string, { provider: string; providerLabel: string; model: string }>();
  const allRows: { provider: string; providerLabel: string; model: string }[] = [];
  const providerSections: ProviderSection[] = [];
  const providerModels = new Map<string, string[]>();

  for (const provider of providers) {
    const models = providerModelsOf(provider, detected[provider.id] ?? []);
    providerModels.set(provider.id, models);
    const visible = models.filter((model) => shown(modelKey(provider.id, model)));
    for (const model of models) {
      const id = modelKey(provider.id, model);
      if (!refs.has(id)) refs.set(id, { provider: provider.id, providerLabel: provider.label, model });
    }
    for (const model of visible) {
      allRows.push({ provider: provider.id, providerLabel: provider.label, model });
    }
    providerSections.push({
      id: provider.id,
      label: provider.label,
      count: visible.length,
      ready: providerReady(provider),
      tip: providerStatusTip(provider),
    });
  }

  const items: CommandItem[] = [];
  const choices: Record<string, PickerChoice> = {};
  const addModelItem = (
    kind: "fav" | "rec" | "model",
    ref: { provider: string; providerLabel: string; model: string },
    group: string | null,
  ): void => {
    const id = itemId(kind, ref.provider, ref.model);
    items.push({
      id,
      label: modelLabel(ref.model),
      keywords: [ref.model, ref.providerLabel, ref.provider, modelLabel(ref.model)],
      ...(group === null ? {} : { group }),
      checked: modelKey(ref.provider, ref.model) === active,
    });
    choices[id] = { kind: "model", provider: ref.provider, providerLabel: ref.providerLabel, model: ref.model };
  };

  const typed = query.trim();
  let favoritesCount = 0;
  let recentsCount = 0;
  if (typed === "") {
    const seenShortcuts = new Set<string>();
    const addShortcut = (keys: string[], group: string, kind: "fav" | "rec"): number => {
      let count = 0;
      for (const id of keys) {
        if (seenShortcuts.has(id) || !shown(id)) continue;
        const ref = refs.get(id);
        if (ref === undefined) continue;
        seenShortcuts.add(id);
        addModelItem(kind, ref, group);
        count += 1;
      }
      return count;
    };
    favoritesCount = addShortcut(favorites, t("models.favorites"), "fav");
    recentsCount = addShortcut(recents, t("models.recents"), "rec");
    for (const section of providerSections) {
      // The group header is the section's first Command row: pressing it (or Enter on it) toggles
      // the group and never chooses a model.
      const headerId = providerItemId(section.id);
      items.push({
        id: headerId,
        label: section.label,
        keywords: [section.label, section.id],
        checked: false,
      });
      choices[headerId] = { kind: "provider", id: section.id };
      if (!providerExpanded(section.id, currentProvider, expandedOverrides)) continue;
      const rows = allRows.filter((row) => row.provider === section.id);
      if (rows.length === 0 && (providerModels.get(section.id) ?? []).length === 0) {
        const id = noModelsItemId(section.id);
        items.push({
          id,
          label: t("models.noModels"),
          keywords: [section.label, section.id],
          disabled: true,
        });
        choices[id] = { kind: "noModels", providerId: section.id, providerLabel: section.label };
        continue;
      }
      for (const row of rows) addModelItem("model", row, null);
    }
  } else {
    for (const row of allRows) addModelItem("model", row, row.providerLabel);
    const needle = typed.toLowerCase();
    const exactMatch = [...refs.values()].some((ref) => ref.model.toLowerCase() === needle);
    // A typed foreign id is offered only for an open catalog: a closed provider never invents an option,
    // and a rejected credential never offers a model for a turn.
    if (
      !exactMatch &&
      providerOpenCatalog(currentProvider) &&
      activeProviderRow !== null &&
      !providerCredentialRejected(activeProviderRow)
    ) {
      const id = "custom";
      items.push({
        id,
        label: fmt(t("models.use"), { model: typed }),
        keywords: [typed],
        checked: false,
      });
      choices[id] = { kind: "custom", provider: currentProvider, model: typed };
    }
  }

  catalogKey = key;
  catalogCache = { items, choices, providers: providerSections, favoritesCount, recentsCount };
  return catalogCache;
}

/**
 * The composer's row, at a strangled centre: the model is the identity, the provider and the effort
 * move to the tooltip, and the agent takes its own line instead of leaving the model as an ellipsis.
 */
const narrowComposer = (): boolean => centerWidth() < 460;

/** Controlled props shared by the agent and effort pickers; omitted, they follow the open task. */
export type AgentPickerProps = {
  provider?: () => string;
  model?: () => string;
  /** The active effort shown in the picker's full provider/model/effort tooltip. */
  effort?: () => string;
  disabled?: () => boolean;
  onSelect?: (provider: string, model: string) => void;
  /** Binds Ctrl/Cmd+Shift+M to this picker; only the task composer owns the shortcut. */
  registerShortcut?: boolean;
  /** Opens the popover above the trigger (the default) or, when `false`, below it. */
  alignTop?: boolean;
};

export type EffortPickerProps = {
  provider?: () => string;
  model?: () => string;
  effort?: () => string;
  disabled?: () => boolean;
  onSelect?: (effort: string) => void;
  /** Opens the popover above the trigger (the default) or, when `false`, below it. */
  alignTop?: boolean;
};

/** Whether the open task locks its pickers: no task, or a turn in flight. */
const taskLocked = (): boolean => {
  const task = currentTask();
  return task === null || isTurning(task.id);
};

/**
 * One model row of the palette: one compact visual line with the active check, model logo, single
 * truncated name and visual state/capability glyphs explained by `Tip` (free dot, CLI Terminal,
 * context, tools/reasoning/vision), plus the sibling favorite/hide buttons. No provider chips,
 * no second prose line: provider, route, free flag, context and effort live in the tooltip.
 * The row's press target is the Command item; the action buttons sit beside it.
 */
function ModelPaletteRow(props: {
  entry: CommandEntry;
  choice: Extract<PickerChoice, { kind: "model" }>;
  activeKey: () => string;
}) {
  const provider = props.choice.provider;
  const model = props.choice.model;
  const id = modelKey(provider, model);
  const label = modelLabel(model);
  const active = (): boolean => props.activeKey() === id;
  const favorite = (): boolean => modelFavorites().includes(id);
  const hidden = (): boolean => hiddenModels().includes(id);
  const tokens = (): number | null => modelContextFor(provider, model);
  const context = (): string | null => {
    const value = tokens();
    return value === null ? null : fmt(t("models.contextCtx"), { value: fmtCompact(value) });
  };
  const maxOutput = (): number | null => modelMaxOutputFor(provider, model);
  const maxOutputText = (): string | null => {
    const value = maxOutput();
    return value === null ? null : fmt(t("models.maxOutput"), { value: fmtCompact(value) });
  };
  const caps = () => modelCaps(provider, model);
  const cliRoute = (): boolean => isOpenCodeProvider(provider) && modelRouteFor(provider, model) === "cli";
  const groupLabel = (): string => props.entry.group ?? props.choice.providerLabel;
  const rowTip = (): string => {
    const parts = [`${props.choice.providerLabel} / ${model}`];
    if (modelFree(provider, model)) parts.push(t("models.freeTip"));
    if (cliRoute()) parts.push(t("opencode.cliTip"));
    const ctx = context();
    if (ctx !== null) parts.push(ctx);
    const maxOut = maxOutputText();
    if (maxOut !== null) parts.push(maxOut);
    const levels = modelEffortsFor(provider, model);
    parts.push(levels.length === 0 ? t("providers.noEfforts") : `${t("settings.effort")}: ${levels.join(", ")}`);
    return parts.join(" · ");
  };
  return (
    <View class="w-full min-w-0 flex-row items-center gap-1" accessibilityLabel={`agent-choice ${groupLabel()} ${model}`}>
      <View class="min-w-0 flex-1 flex-row items-center gap-1.5 py-1">
        <View class="w-4 shrink-0 items-center justify-center">
          {active() ? <Glyph name="Check" size={GLYPH_SIZE.badge} tone="primary" /> : null}
        </View>
        <ModelLogo provider={provider} model={model} size={GLYPH_SIZE.logo} />
        <Tip tip={fullTip(rowTip())} class="min-w-0 flex-1 flex-row items-center">
          <Text class="min-w-0 flex-1 truncate text-sm text-popover-foreground">{label}</Text>
        </Tip>
        {modelFree(provider, model) ? (
          <Tip tip={fullTip(t("models.freeTip"))} class="shrink-0">
            <View
              class="size-1.5 rounded-full bg-success"
              accessibilityLabel={`agent-free ${provider} ${model}`}
            />
          </Tip>
        ) : null}
        {cliRoute() ? (
          <Tip tip={fullTip(t("opencode.cliTip"))} class="shrink-0">
            <View accessibilityLabel={`agent-route ${provider} cli`}>
              <Glyph name="Terminal" size={GLYPH_SIZE.badge} tone="success" />
            </View>
          </Tip>
        ) : null}
        {caps().tools === true ? (
          <Tip tip={fullTip(t("models.capTools"))} class="shrink-0">
            <Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" />
          </Tip>
        ) : null}
        {caps().reasoning === true ? (
          <Tip tip={fullTip(t("models.capReasoning"))} class="shrink-0">
            <Glyph name="Brain" size={GLYPH_SIZE.badge} tone="neutral" />
          </Tip>
        ) : null}
        {caps().vision === true ? (
          <Tip tip={fullTip(t("models.capVision"))} class="shrink-0">
            <Glyph name="Image" size={GLYPH_SIZE.badge} tone="neutral" />
          </Tip>
        ) : null}
        {context() === null ? null : (
          <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{context() ?? ""}</Text>
        )}
        {maxOutputText() === null ? null : (
          <Text
            class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground"
            accessibilityLabel={`agent-max-output ${provider} ${model}`}
          >
            {maxOutputText() ?? ""}
          </Text>
        )}
      </View>
      <Tip tip={fullTip(favorite() ? t("models.favoriteRemove") : t("models.favoriteAdd"))}>
        <Button
          accessibilityLabel={favorite() ? t("models.favoriteRemove") : t("models.favoriteAdd")}
          onPress={() => toggleModelFavorite(provider, model)}
          class={`size-6 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Glyph name="Star" size={GLYPH_SIZE.badge} tone={favorite() ? "warning" : "neutral"} />
        </Button>
      </Tip>
      <Tip tip={fullTip(hidden() ? t("models.unhide") : t("models.hide"))}>
        <Button
          accessibilityLabel={hidden() ? t("models.unhide") : t("models.hide")}
          onPress={() => toggleModelHidden(provider, model)}
          class={`size-6 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Glyph name={hidden() ? "Eye" : "EyeOff"} size={GLYPH_SIZE.badge} tone="neutral" />
        </Button>
      </Tip>
    </View>
  );
}

/**
 * A provider's group header inside the palette: the disclosure button showing the chevron, the
 * provider mark, availability dot (its `Tip` explains installed CLI / credentials / availability),
 * name and visible model count. Pressing it (or Enter while its Command row is highlighted)
 * toggles the group without choosing a model.
 */
function ProviderPaletteHeader(props: {
  section: ProviderSection;
  expanded: () => boolean;
  onToggle: () => void;
}) {
  const expanded = (): boolean => props.expanded();
  return (
    <View class="w-full min-w-0 flex-row items-center gap-1" accessibilityLabel={`agent-group ${props.section.id}`}>
      <Button
        accessibilityLabel={`agent-provider-toggle ${props.section.id}`}
        expanded={expanded()}
        onPress={props.onToggle}
        class={`w-full min-w-0 flex-row items-center gap-2 px-0.5 py-1 hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`}
      >
        <Glyph name={expanded() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
        <ProviderLogo provider={props.section.id} size={GLYPH_SIZE.logo} tone="neutral" />
        <Tip tip={fullTip(props.section.tip)} class="shrink-0">
          <View
            class={`size-2 shrink-0 rounded-full ${props.section.ready ? "bg-success" : "bg-warning"}`}
            accessibilityLabel={`${props.section.ready ? "agent-provider-ready" : "agent-provider-warn"} ${props.section.id}`}
          />
        </Tip>
        <Text class="min-w-0 flex-1 truncate text-xs font-semibold uppercase tracking-wide text-muted-foreground">{props.section.label}</Text>
        <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{String(props.section.count)}</Text>
      </Button>
    </View>
  );
}

/**
 * The agent of the task: a native Popover holding a virtualized Command palette with Favorites,
 * Recents, collapsible provider groups and global search. With controlled props it edits any
 * provider/model pair (the project) and keeps the same props API.
 */
export function AgentPicker(props?: AgentPickerProps) {
  const fitRef = scopedFit();
  const agentOpen = signal(false);
  const agentQuery = signal("");
  /** Provider groups whose header the person toggled this opening; `null` is the default (active only). */
  const expandedProviders = signal<Record<string, boolean> | null>(null);
  /** The palette header's eye: it shows the models the rows' eyes hid, until it is pressed again. */
  const showHidden = signal(false);
  const task = () => currentTask();
  const controlled = props?.provider !== undefined;
  const rawProvider = (): string => {
    if (props?.provider) return props.provider();
    const current = task();
    if (current === null) return "";
    return pendingAgent("task", current.id)?.provider ?? current.provider ?? "";
  };
  const rawModel = (): string => {
    if (props?.model) return props.model();
    const current = task();
    if (current === null) return "";
    return pendingAgent("task", current.id)?.model ?? current.model ?? "";
  };
  const pair = () => pairForDisplay(rawProvider(), rawModel());
  const provider = (): string => pair().provider;
  const model = (): string => pair().model;
  const locked = (): boolean => (props?.disabled ? props.disabled() : controlled ? false : taskLocked());
  const activeKey = (): string => (controlled || task() !== null ? modelKey(provider(), model()) : "");
  const refreshModels = (): void => {
    const id = provider();
    if (id !== "") fetchProviderModels(id);
  };
  const providerExpandedNow = (id: string): boolean => providerExpanded(id, provider(), expandedProviders());
  const toggleProvider = (id: string): void => {
    const current = expandedProviders();
    const next: Record<string, boolean> = current === null ? { [provider()]: true } : { ...current };
    next[id] = !providerExpandedNow(id);
    expandedProviders.set(next);
  };
  const openPicker = (next: boolean): void => {
    if (next && !locked()) {
      agentQuery.set("");
      expandedProviders.set(null);
      agentOpen.set(true);
      refreshModels();
    } else {
      agentOpen.set(false);
    }
  };
  if (props?.registerShortcut !== false) {
    openAgentPickerFn = () => {
      if (!locked()) openPicker(!agentOpen());
    };
  }
  effect(() => {
    if (locked()) agentOpen.set(false);
  });
  const providers = () => snapshot().providers;
  const entry = () => providers().find((item) => item.id === provider()) ?? null;
  const modelText = () => model();
  const providerText = (): string => entry()?.label ?? provider();
  const providerRoutesCli = (): boolean => isOpenCodeProvider(provider()) && modelRouteFor(provider(), modelText()) === "cli";
  const currentEffort = (): string => (props?.effort ? props.effort() : effortOf(task()));
  const pickerTip = (): string => {
    const current = entry();
    const credentialTip = current === null ? "" : credentialStatusTip(current);
    const credential = credentialTip === "" ? "" : ` · ${credentialTip}`;
    if (modelText() === "") return `${providerText()} · ${t("integrations.local.noModel")}${credential}`;
    const base = `${providerText()} / ${modelText()}`;
    const flags: string[] = [];
    if (modelFree(provider(), modelText())) flags.push(t("models.freeTip"));
    if (providerRoutesCli()) flags.push(t("opencode.cliRoute"));
    const marks = flags.length === 0 ? "" : ` · ${flags.join(" · ")}`;
    const tokens = modelContextFor(provider(), modelText());
    const context = tokens === null ? "" : ` · ${fmt(t("models.contextCtx"), { value: fmtCompact(tokens) })}`;
    const maxOutput = modelMaxOutputFor(provider(), modelText());
    const maxOut = maxOutput === null ? "" : ` · ${fmt(t("models.maxOutput"), { value: fmtCompact(maxOutput) })}`;
    const raw = modelEffortsFor(provider(), modelText());
    if (raw.length === 0) return `${base}${marks}${context}${maxOut} · ${t("providers.noEfforts")}${credential}`;
    return `${base}${marks}${context}${maxOut} · ${effortLabel(resolveEffort(currentEffort(), effortLevels(raw, true)))}${credential}`;
  };
  const pickerData = computed(() =>
    buildPickerCatalog(
      agentQuery(),
      showHidden(),
      modelFavorites(),
      modelRecents(),
      hiddenModels(),
      modelPrefsRevision(),
      activeKey(),
      provider(),
      expandedProviders(),
    ),
  );
  const hiddenCount = computed(() => hiddenModels().length);
  const chooseModel = (nextProvider: string, nextModel: string): void => {
    agentOpen.set(false);
    agentQuery.set("");
    const chosen = pairForDisplay(nextProvider, nextModel);
    if (props?.onSelect) props.onSelect(chosen.provider, chosen.model);
    else setTaskAgent(chosen.provider, chosen.model);
    rememberModel(chosen.provider, chosen.model);
    if (chosen.provider !== "") fetchProviderModels(chosen.provider);
  };
  const chooseChoice = (choice: PickerChoice | undefined): void => {
    if (choice === undefined) return;
    if (choice.kind === "provider") {
      toggleProvider(choice.id);
      return;
    }
    if (choice.kind === "noModels") return;
    chooseModel(choice.provider, choice.model);
  };
  const renderGroup = (group: CommandGroup) => {
    const heading = group.heading;
    const data = pickerData();
    if (heading === t("models.favorites") || heading === t("models.recents")) {
      const favorites = heading === t("models.favorites");
      return (
        <View
          class="w-full flex-row items-center gap-2 px-2.5 pt-2 pb-1"
          accessibilityLabel={favorites ? "agent-group favorites" : "agent-group recents"}
        >
          <Glyph name={favorites ? "Star" : "Clock"} size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="min-w-0 flex-1 truncate text-xs font-semibold uppercase tracking-wide text-muted-foreground">{heading}</Text>
          <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
            {String(favorites ? data.favoritesCount : data.recentsCount)}
          </Text>
        </View>
      );
    }
    const section = data.providers.find((item) => item.label === heading);
    if (section === undefined) {
      return <Text class="min-w-0 px-2.5 pt-2 pb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">{heading}</Text>;
    }
    return (
      <View class="w-full flex-row items-center gap-2 px-2.5 pt-2 pb-1" accessibilityLabel={`agent-group ${section.id}`}>
        <ProviderLogo provider={section.id} size={GLYPH_SIZE.logo} tone="neutral" />
        <Tip tip={fullTip(section.tip)} class="shrink-0">
          <View
            class={`size-2 shrink-0 rounded-full ${section.ready ? "bg-success" : "bg-warning"}`}
            accessibilityLabel={`${section.ready ? "agent-provider-ready" : "agent-provider-warn"} ${section.id}`}
          />
        </Tip>
        <Text class="min-w-0 flex-1 truncate text-xs font-semibold uppercase tracking-wide text-muted-foreground">{heading}</Text>
        <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{String(section.count)}</Text>
      </View>
    );
  };
  const renderItem = (item: CommandEntry) => {
    const choice = pickerData().choices[item.id];
    if (choice === undefined) {
      return (
        <View class="min-w-0 flex-1 py-1" accessibilityLabel={`agent-choice ${item.group ?? ""} no-models`}>
          <Text class="truncate text-xs text-muted-foreground">{item.label}</Text>
        </View>
      );
    }
    if (choice.kind === "noModels") {
      const provider = pickerData().providers.find((entry) => entry.id === choice.providerId);
      const tip = provider?.tip ?? t("models.providerUnavailable");
      return (
        <View class="min-w-0 flex-1 flex-row items-center gap-1.5 py-1" accessibilityLabel={`agent-choice ${choice.providerLabel} no-models`}>
          <Tip tip={fullTip(tip)} class="shrink-0">
            <Glyph name="CircleAlert" size={GLYPH_SIZE.badge} tone="warning" />
          </Tip>
          <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{item.label}</Text>
        </View>
      );
    }
    if (choice.kind === "provider") {
      const section = pickerData().providers.find((entry) => entry.id === choice.id);
      if (section === undefined) return <View />;
      return (
        <ProviderPaletteHeader
          section={section}
          expanded={() => providerExpandedNow(choice.id)}
          onToggle={() => toggleProvider(choice.id)}
        />
      );
    }
    if (choice.kind === "custom") {
      return (
        <View class="w-full min-w-0 flex-row items-center gap-2" accessibilityLabel={`agent-choice custom ${choice.model}`}>
          <Glyph name="CornerDownLeft" size={GLYPH_SIZE.badge} tone="primary" />
          <Text class="min-w-0 flex-1 truncate text-sm text-popover-foreground">{fmt(t("models.use"), { model: choice.model })}</Text>
        </View>
      );
    }
    return <ModelPaletteRow entry={item} choice={choice} activeKey={activeKey} />;
  };
  return (
    <If
      when={providers().length === 0}
      else={
        <View
          class={`${controlled || !narrowComposer() ? "flex-1" : "w-full"} min-w-0 flex-row items-center gap-1`}
          style={!controlled && narrowComposer() ? { width: "100%" } : { maxWidth: 560 }}
          accessibilityLabel="agent-picker"
        >
          <Tip tip={fullTip(pickerTip())} class="min-w-0 flex-1 flex-row items-center">
            <Popover
              class="min-w-0 flex-1"
              open={!locked() && agentOpen()}
              onOpenChange={(event) => openPicker(event.open)}
              onCancel={() => agentOpen.set(false)}
              placement={props?.alignTop === false ? "bottom" : "top"}
              align="start"
              offset={8}
              margin={8}
              closeOnEscape
              popupClass={`w-[30rem] max-w-full overflow-hidden border border-border/80 bg-popover p-0 shadow-lg ${round("surface")}`}
              trigger={
                <Button
                  ref={fitRef("composer-agent")}
                  accessibilityLabel="agent-select"
                  expanded={!locked() && agentOpen()}
                  hasPopup
                  disabled={locked()}
                  disabledStyle={{ opacity: 0.5, cursor: "not-allowed" }}
                  class={`w-full min-w-0 h-8 flex-row items-center gap-1.5 border border-transparent px-2.5 hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${round("control")} ${FOCUS} ${DISABLED}`}
                >
                  <ModelLogo provider={provider()} model={modelText()} size={GLYPH_SIZE.logo} />
                  {/* The model keeps twice the room of the provider; the provider gives way first. */}
                  <Text
                    class="overflow-hidden truncate text-xs text-foreground"
                    style={{ flexGrow: 2, flexShrink: 1, flexBasis: 0, minWidth: 40 }}
                    accessibilityLabel="agent-model"
                  >
                    {modelText() === "" ? t("integrations.local.noModel") : modelLabel(modelText())}
                  </Text>
                  {modelText() !== "" && modelFree(provider(), modelText()) ? (
                    <View
                      class="size-1.5 shrink-0 rounded-full bg-success"
                      accessibilityLabel="agent-trigger-free"
                    />
                  ) : null}
                  {providerRoutesCli() ? (
                    <View class="shrink-0" accessibilityLabel="agent-trigger-route">
                      <Glyph name="Terminal" size={GLYPH_SIZE.badge} tone="success" />
                    </View>
                  ) : null}
                  <ProviderLogo provider={provider()} size={GLYPH_SIZE.logo} tone="neutral" />
                  {entry() === null ? null : (
                    <View
                      class={`size-1.5 shrink-0 rounded-full ${providerReady(entry()!) ? "bg-success" : "bg-warning"}`}
                    />
                  )}
                  <Text
                    class="overflow-hidden truncate text-xs text-muted-foreground"
                    style={{ flexGrow: 1, flexShrink: 1, flexBasis: 0, minWidth: 0, maxWidth: 96 }}
                    accessibilityLabel="agent-provider"
                  >
                    {providerText()}
                  </Text>
                  <View class="shrink-0 items-center justify-center">
                    <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
                  </View>
                </Button>
              }
            >
              <Command
                class="w-full min-w-0"
                accessibilityLabel={t("models.choose")}
                searchAccessibilityLabel={t("models.searchPlaceholder")}
                placeholder={t("models.searchPlaceholder")}
                autoFocus
                query={agentQuery()}
                onQueryChange={(event) => agentQuery.set(event.query)}
                items={pickerData().items}
                separator={false}
                listClass="max-h-80 p-1"
                searchBarClass="flex-row items-center gap-2 border-b border-border/60 px-2.5 py-2"
                searchClass="min-w-0 flex-1 bg-transparent text-xs text-foreground"
                searchPrefix={<Glyph name="Search" size={GLYPH_SIZE.action} tone="neutral" />}
                searchStyle={{ fontSize: 13 }}
                searchSuffix={hiddenCount() === 0 ? undefined : (
                  <Tip tip={fullTip(showHidden() ? t("models.hideHidden") : t("models.showHidden"))}>
                    <Button
                      accessibilityLabel={showHidden() ? t("models.hideHidden") : t("models.showHidden")}
                      onPress={() => showHidden.set(!showHidden())}
                      class={`size-7 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${FOCUS} ${DISABLED} ${showHidden() ? "bg-accent text-primary" : ""} ${round("control")}`}
                    >
                      <Glyph name={showHidden() ? "Eye" : "EyeOff"} size={GLYPH_SIZE.badge} tone={showHidden() ? "primary" : "neutral"} />
                    </Button>
                  </Tip>
                )}
                itemClass={`group flex-row items-center gap-2 px-2 py-1 hover:bg-accent focus:bg-accent checked:bg-primary/10 ${round("control")}`}
                groupClass="text-xs font-medium uppercase tracking-wide text-muted-foreground"
                empty={<Text class="px-2 py-3 text-xs text-muted-foreground">{t("models.noMatch")}</Text>}
                footer={
                  <View class="flex-row items-center justify-between gap-2 border-t border-border/60 px-2.5 pt-1.5 pb-1" accessibilityLabel="agent-picker-footer">
                    <Text class="min-w-0 truncate text-xs text-muted-foreground">{t("models.nav")}</Text>
                    {modelText() === "" ? null : (
                      <Text class="shrink-0 max-w-[14rem] truncate font-mono text-xs text-muted-foreground">{`${providerText()} / ${modelText()}`}</Text>
                    )}
                  </View>
                }
                renderGroup={renderGroup}
                renderItem={renderItem}
                onSelect={(event) => chooseChoice(pickerData().choices[event.id])}
                onCancel={() => agentOpen.set(false)}
              />
            </Popover>
          </Tip>
        </View>
      }
    >
      <View class="min-w-0 flex-1 flex-row items-center gap-1 px-2" accessibilityLabel="agent-picker">
        <ProviderLogo provider={provider()} size={GLYPH_SIZE.logo} tone="neutral" />
        <Text class="min-w-0 max-w-40 truncate text-xs text-muted-foreground" accessibilityLabel="agent-current">{`${providerText()} · ${modelText() === "" ? t("integrations.local.noModel") : modelText()}`}</Text>
      </View>
    </If>
  );
}

/**
 * Independent reasoning-effort selector, shown beside `AgentPicker` only when the active
 * `(provider, model)` declares real supported effort levels. With controlled props it edits any pair.
 * Opening the list refreshes the active provider's models and efforts; without levels the control
 * stays hidden and the agent picker's hint says no levels were declared.
 */
export function EffortPicker(props?: EffortPickerProps) {
  const task = () => currentTask();
  const controlled = props?.provider !== undefined;
  const rawProvider = (): string | undefined => {
    if (props?.provider) return props.provider();
    const current = task();
    if (current === null) return undefined;
    return pendingAgent("task", current.id)?.provider ?? current.provider;
  };
  const rawModel = (): string | undefined => {
    if (props?.model) return props.model();
    const current = task();
    if (current === null) return undefined;
    return pendingAgent("task", current.id)?.model ?? current.model;
  };
  const pair = () => pairForDisplay(rawProvider() ?? "", rawModel() ?? "");
  const provider = (): string => pair().provider;
  const model = (): string => pair().model;
  const locked = (): boolean => (props?.disabled ? props.disabled() : controlled ? false : taskLocked());
  const efforts = () => modelEffortsFor(provider(), model());
  const options = stableEffortLevels("effort-select", provider, model, efforts, true);
  const activeEffort = () => resolveEffort(props?.effort ? props.effort() : effortOf(task()), options());
  const chooseEffort = (effort: string): void => {
    if (props?.onSelect) props.onSelect(effort);
    else setOrchestratorEffort(effort);
  };
  const rawEffort = (): string => (props?.effort ? props.effort() : effortOf(task()));
  return (
    <If when={options().length > 0 || isSelectOpen("effort-select")}>
      <View class="shrink-0" accessibilityLabel="effort-picker">
        <Tip tip={fullTip(`${t("settings.effort")}: ${effortLabel(activeEffort())}`)} class="shrink-0">
          <EffortSelect
            label="effort-select"
            currentLabel="effort-current"
            variant="ghost"
            value={rawEffort()}
            levels={options()}
            includeDefault
            onChange={chooseEffort}
            disabled={locked()}
            placement={props?.alignTop === false ? "bottom" : "top"}
            widthClass="w-44"
            optionsLabel="effort-options"
          />
        </Tip>
      </View>
    </If>
  );
}

/** The provider the open task will use: its pending pick or the snapshot's effective pair. */
function taskProviderRow(): { provider: Provider; model: string } | null {
  const current = currentTask();
  if (current === null) return null;
  const pending = pendingAgent("task", current.id);
  const id = pending?.provider ?? current.provider ?? "";
  const row = snapshot().providers.find((provider) => provider.id === id) ?? null;
  if (row === null) return null;
  return { provider: row, model: pending?.model ?? current.model ?? "" };
}

/** What the box says while it is empty: a turn running, a task waiting on the person, or the usual prompt. */
function placeholder(): string {
  return currentTask()?.state === "awaiting-user" ? t("chat.replyPlaceholder") : t("task.messagePlaceholder");
}

function insertedSlice(previous: string, next: string): string {
  if (next.length <= previous.length) return "";
  let start = 0;
  const minLen = Math.min(previous.length, next.length);
  while (start < minLen && previous.charCodeAt(start) === next.charCodeAt(start)) start += 1;
  let endPrev = previous.length;
  let endNext = next.length;
  while (endPrev > start && endNext > start && previous.charCodeAt(endPrev - 1) === next.charCodeAt(endNext - 1)) {
    endPrev -= 1;
    endNext -= 1;
  }
  return next.slice(start, endNext);
}

/**
 * The message box of the task. The text is a draft of its own task: leaving and coming back keeps it,
 * and another task never shows it. Send needs text and no turn in flight; Stop only has something to
 * stop while one runs. Attachments stay with the task's draft.
 */
export function Composer() {
  const fitRef = scopedFit();
  cleanup(() => {
    composerInput = null;
  });
  effect(() => {
    composerSeed();
    const id = selectedTaskId();
    if (id !== null) untracked(() => applyComposerSeed(id));
  });
  const contentHeight = signal(52);
  let pendingLargePaste: { taskId: string; previous: string } | null = null;
  const blockedProvider = (): Provider | null => {
    const agent = taskProviderRow();
    return agent !== null && credentialBlocksModel(agent.provider, agent.model) ? agent.provider : null;
  };
  const credentialBlocked = (): boolean => blockedProvider() !== null;
  const credentialMessage = (): string => credentialSendMessage(blockedProvider()) || t("providers.rejectedHint");
  const submit = () => {
    const id = selectedTaskId();
    if (id === null || credentialBlocked()) return;
    const value = composerDraft(id).trim();
    const files = (composerAttachments()[id] ?? []).length;
    const media = (composerMedia()[id] ?? []).length;
    if (value === "" && files === 0 && media === 0) return;
    clearComposer(id);
    sendChat(id, value);
  };
  registerComposerSend(submit);
  const turning = () => isTurning(selectedTaskId() ?? "");
  // A draft carries text, an attachment or a picture: an asset just adopted is enough to send, as in the legacy.
  const empty = () =>
    composerDraft(selectedTaskId() ?? "").trim() === "" &&
    (composerAttachments()[selectedTaskId() ?? ""] ?? []).length === 0 &&
    (composerMedia()[selectedTaskId() ?? ""] ?? []).length === 0;
  const projectId = () => currentProject()?.id ?? "";
  return (
    <View class="shrink-0 gap-2 px-6 pb-3 pt-1" accessibilityLabel="composer">
      <TurnStatus />
      {credentialBlocked() ? (
        <Tip tip={fullTip(credentialMessage())} class="shrink-0 self-start">
          <View class="flex-row items-center gap-1.5" accessibilityLabel="composer-credential-rejected">
            <Glyph name="CircleAlert" size={GLYPH_SIZE.action} tone="warning" />
            <Text class="min-w-0 text-xs text-warning">{t("credentials.state.rejected")}</Text>
          </View>
        </Tip>
      ) : null}
      {chatError() !== null && (chatError()?.taskId === (selectedTaskId() ?? "") || chatError()?.taskId === "") ? (
        <ErrorBanner label="chat-error" text={chatError()?.message ?? ""} />
      ) : null}
      {/* One surface: the message area and the toolbar sit inside it, split by a hairline. */}
      <View ref={fitRef("composer-box")} class={`overflow-hidden border border-border/80 bg-input hover:border-ring/70 ${round("surface")}`} accessibilityLabel="composer-box">
        <View class="min-w-0 gap-2 px-2.5 pt-2 pb-1">
          {(composerAttachments()[selectedTaskId() ?? ""] ?? []).length === 0 ? null : <View class="flex-row flex-wrap gap-2" accessibilityLabel="attachment-chips">
            {(composerAttachments()[selectedTaskId() ?? ""] ?? []).map((file) => (
              <View class={`flex-row items-center gap-2 border border-border px-2 py-1 ${round("control")}`} accessibilityLabel={`attachment ${file.path}`}>
                <Text class="font-mono text-xs text-foreground">{file.name}</Text>
                <IconButton icon="X" label={`${t("common.remove")} ${file.name}`} hint={t("common.remove")} onPress={() => removeAttachment(selectedTaskId() ?? "", file.path)} />
              </View>
            ))}
          </View>}
          {(composerMedia()[selectedTaskId() ?? ""] ?? []).length === 0 ? null : <View class="flex-row flex-wrap gap-2" accessibilityLabel="media-chips">
            {(composerMedia()[selectedTaskId() ?? ""] ?? []).map((asset) => (
              <View class={`flex-row items-center gap-2 border border-border py-1 ps-1 pe-2 ${round("control")}`} accessibilityLabel={`media ${asset.id}`}>
                {asset.kind === "image" && mediaUrlOf(projectId(), asset.id) !== "" ? (
                  <Image src={mediaUrlOf(projectId(), asset.id)} class={`size-8 shrink-0 ${round("control")}`} style={{ objectFit: "cover" }} />
                ) : (
                  <View class={`size-8 shrink-0 items-center justify-center bg-muted/60 ${round("control")}`}>
                    <Glyph name={asset.kind === "audio" ? "AudioLines" : asset.kind === "video" ? "FileVideo" : asset.kind === "image" ? "Image" : "FileImage"} size={GLYPH_SIZE.action} tone="neutral" />
                  </View>
                )}
                <Tip tip={fullTip(asset.name)} class="min-w-0">
                  <View class="min-w-0">
                    <Text class="truncate text-xs text-foreground">{asset.name}</Text>
                    <Text class="truncate text-xs text-muted-foreground">{`${asset.kind} · ${fmtBytes(asset.bytes)}`}</Text>
                  </View>
                </Tip>
                <IconButton icon="X" label={`${t("common.remove")} ${asset.name}`} hint={t("common.remove")} size={GLYPH_SIZE.mark} onPress={() => removeMedia(selectedTaskId() ?? "", asset.id)} />
              </View>
            ))}
          </View>}

          {/* The container also bounds the intrinsic size of the native input. */}
          <View class="shrink-0 overflow-hidden" style={{ height: empty() ? 52 : contentHeight(), minHeight: 52, maxHeight: 192 }}>
            <Input
              ref={(node) => { composerInput = node; fitRef("composer-input")(node); }}
              accessibilityLabel={t("chat.message")}
              multiline
              autoFocus
              value={composerDraft(selectedTaskId() ?? "")}
              onPaste={(event) => {
                const current = selectedTaskId();
                if (current === null || settings().largePasteAsFile === false) return;
                if (event.text.length >= LARGE_PASTE_THRESHOLD) {
                  pendingLargePaste = { taskId: current, previous: composerDraft(current) };
                  saveLargePaste(current, event.text);
                }
              }}
              onChange={(event) => {
                const current = selectedTaskId();
                if (current === null) return;
                const previous = composerDraft(current);
                if (pendingLargePaste !== null && pendingLargePaste.taskId === current) {
                  const restore = pendingLargePaste.previous;
                  pendingLargePaste = null;
                  composerText.set({ ...composerText(), [current]: event.value });
                  queueMicrotask(() => {
                    composerText.set({ ...composerText(), [current]: restore });
                  });
                  return;
                }
                if (settings().largePasteAsFile !== false && event.value.length - previous.length >= LARGE_PASTE_THRESHOLD) {
                  const inserted = insertedSlice(previous, event.value);
                  if (inserted.length >= LARGE_PASTE_THRESHOLD) {
                    saveLargePaste(current, inserted);
                    composerText.set({ ...composerText(), [current]: event.value });
                    queueMicrotask(() => {
                      composerText.set({ ...composerText(), [current]: previous });
                    });
                    return;
                  }
                }
                composerText.set({ ...composerText(), [current]: event.value });
              }}
              submitBehavior={settingBool("enterToSend") ? "submit" : "newline"}
              onSubmit={() => {
                if (settingBool("enterToSend")) submit();
              }}
              placeholder={placeholder()}
              onContentSizeChange={(event) => contentHeight.set(Math.max(52, Math.min(192, event.size.height + 8)))}
              style={{ height: "100%", minHeight: 52, maxHeight: 192 }}
              class="min-h-[52px] max-h-48 border-0 bg-transparent px-0 py-0 text-sm text-foreground"
            />
          </View>
        </View>
        <View
          ref={fitRef("composer-row")}
          class={`min-w-0 px-2.5 py-2 text-xs ${narrowComposer() ? "flex-col gap-1" : "flex-row items-center gap-1.5"}`}
          accessibilityLabel="composer-row"
        >
          {/* A strangled centre puts the agent on its own line: sharing one row with four
              actions left the model name as an ellipsis. */}
          <If when={narrowComposer()} else={
            <>
              <Tip tip={fullTip(t("chat.attachHint"))}>
                <Button
                  disabled={selectedTaskId() === null}
                  class={`size-8 items-center justify-center hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${FOCUS} ${DISABLED} ${round("control")}`}
                  accessibilityLabel="attach-files"
                  onPress={pickAttachments}
                >
                  <Glyph name="Paperclip" size={15} tone="neutral" />
                </Button>
              </Tip>
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5" accessibilityLabel="composer-pickers">
                <AgentPicker />
                <EffortPicker />
              </View>
            </>
          }>
            <View class="w-full">
              <AgentPicker />
            </View>
          </If>
          <View class={narrowComposer() ? "min-w-0 flex-row items-center gap-1.5" : "shrink-0 flex-row items-center gap-1.5"} accessibilityLabel="composer-actions">
            {narrowComposer() ? (
              <Tip tip={fullTip(t("chat.attachHint"))}>
                <Button
                  disabled={selectedTaskId() === null}
                  class={`size-8 items-center justify-center hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${FOCUS} ${DISABLED} ${round("control")}`}
                  accessibilityLabel="attach-files"
                  onPress={pickAttachments}
                >
                  <Glyph name="Paperclip" size={15} tone="neutral" />
                </Button>
              </Tip>
            ) : null}
            {narrowComposer() ? <EffortPicker /> : null}
            {narrowComposer() ? <View class="flex-1" /> : null}
            {turning() ? <Tip tip={fullTip(t("chat.stop"))}><Button
              ref={fitRef("composer-stop")}
              class={`size-8 items-center justify-center hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`}
              accessibilityLabel="stop-turn"
              onPress={() => {
                const current = selectedTaskId();
                if (current !== null) cancelChat(current);
              }}
            ><Glyph name="CircleStop" size={15} tone="neutral" /></Button></Tip> : null}
            <Tip tip={fullTip(credentialBlocked() ? credentialMessage() : t("chat.send"))}>
              <Button
                ref={fitRef("composer-send")}
                accessibilityLabel="send-message"
                disabled={empty() || credentialBlocked()}
                style={{ backgroundColor: token("primary"), opacity: empty() || credentialBlocked() ? 0.5 : 1 }}
                disabledStyle={{ backgroundColor: token("primary"), opacity: 0.5 }}
                onPress={submit}
                class={`size-8 items-center justify-center bg-primary hover:bg-primary/90 active:opacity-90 ${FOCUS} ${DISABLED} ${round("control")}`}
              >
                <Glyph name="SendHorizontal" size={GLYPH_SIZE.card} color="primary-foreground" />
              </Button>
            </Tip>
          </View>
        </View>
      </View>
    </View>
  );
}
