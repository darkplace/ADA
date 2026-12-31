import { Text, View, computed, type JSX } from "nsh";
import { Button, Select } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { openPanel } from "../panels";
import { pluginList } from "../plugins";
import { modelEffortsFor, modelOffered, orderedProviderRows, pairForDisplay, providerCredentialRejected, providerOpenCatalog, settingStr, snapshot, t } from "../store";
import type { ChainTarget, PluginSummary, Provider } from "../types";
import { CommitField, SearchableSelect, SelectTrigger, modelOptions, selectItem, selectPopup } from "../ui/inputs";
import { resolveEffort, stableEffortLevels } from "../ui/effort";
import { ActionButton, DISABLED, FOCUS, IconButton, InfoHint, round } from "../ui/kit";
import { CredentialBadges } from "../ui/credential";
import { Badge, CollapsibleSection, EmptyNote, ErrorBanner, insetCard } from "../ui/surfaces";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap, refreshRuntimeHealth, runtimeHealthBusy, runtimeHealthError, runtimeHealthMap } from "../wave4";

export type TargetRole = "orchestrator" | "specialist";

function providerModels(providerId: string): string[] {
  const row = snapshot().providers.find((p) => p.id === providerId);
  const all = [...(row?.models ?? []), ...(providerModelsMap()[providerId] ?? [])];
  return row === undefined ? all : all.filter((model) => modelOffered(row, model));
}

function runtimeModels(runtimeId: string): string[] {
  return [
    ...(snapshot().workspaceChoices?.runtimes.find((r) => r.id === runtimeId)?.models ?? []),
    ...(runtimeHealthMap()[runtimeId]?.models ?? []),
  ];
}

function inheritedOrchestrator(): string {
  const provider = settingStr("provider") || snapshot().selectedProvider;
  const model = settingStr("model") || snapshot().selectedModel;
  const pair = pairForDisplay(provider, model);
  if (pair.provider === "" && pair.model === "") return t("common.none");
  if (pair.provider === "") return pair.model;
  return `${pair.provider} · ${pair.model === "" ? t("common.none") : pair.model}`;
}

function DestinationRow(props: {
  role: TargetRole;
  index: number;
  choice: () => ChainTarget;
  fixed: boolean;
  first: boolean;
  last: boolean;
  defaultEffort: string;
  onChange: (next: ChainTarget) => void;
  onUp: () => void;
  onDown: () => void;
  onRemove: () => void;
}) {
  const c = () => props.choice();
  const isSpecialist = props.role === "specialist";
  const runtimes = () => snapshot().workspaceChoices?.runtimes ?? [];
  const runtimeIds = (): { id: string; label: string }[] => {
    const seen = new Set<string>();
    const rows: { id: string; label: string }[] = [];
    const push = (id: string, label?: string): void => {
      if (id === "" || id === "default" || seen.has(id)) return;
      seen.add(id);
      rows.push({ id, label: label || id });
    };
    if (runtimes().length > 0) for (const r of runtimes()) push(r.id, r.label ?? r.id);
    else for (const id of snapshot().choices.specialistRuntimes) push(id, id);
    return rows;
  };

  const destinations = () => {
    const current = c().provider ?? "";
    const apis = orderedProviderRows()
      .filter((p) => p.id === current || !providerCredentialRejected(p))
      .map((p) => ({ value: `api:${p.id}`, title: p.label }));
    if (!apis.some((item) => item.value === "api:local")) apis.unshift({ value: "api:local", title: t("integrations.local.engine") });
    const clis = runtimeIds().map((r) => ({ value: `cli:${r.id}`, title: r.label }));
    const defaults = isSpecialist ? [{ value: "default", title: t("common.default") }] : [];
    return [...defaults, ...apis, ...clis];
  };
  const providerRow = (): Provider | null => {
    if (!currentDest().startsWith("api:")) return null;
    const id = c().provider ?? "";
    return snapshot().providers.find((p) => p.id === id) ?? null;
  };

  const currentDest = () => {
    const runtime = c().runtime ?? "";
    if (!isSpecialist) return runtime && c().engine !== "api" ? `cli:${runtime}` : `api:${c().provider ?? ""}`;
    if (c().engine === "api" && c().provider) return `api:${c().provider}`;
    if (runtime === "" || runtime === "default") return c().provider ? `api:${c().provider}` : "default";
    return `cli:${runtime}`;
  };
  const isDefaultDest = (): boolean => isSpecialist && currentDest() === "default";
  const currentDestTitle = () =>
    destinations().find((item) => item.value === currentDest())?.title ??
    (isDefaultDest() ? t("common.default") : currentDest().replace(/^(api|cli):/, ""));

  const models = computed(
    () => {
      const dest = currentDest();
      if (dest === "default") return [];
      return dest.startsWith("cli:") ? runtimeModels(c().runtime ?? "") : providerModels(c().provider ?? "");
    },
    { equals: (a, b) => a.length === b.length && a.every((m, i) => m === b[i]) },
  );
  const catalogEmpty = (): boolean => currentDest().startsWith("cli:") && models().length === 0;
  const providerRejected = (): boolean => {
    const row = providerRow();
    return providerCredentialRejected(row) && models().length === 0;
  };
  const openProvider = (): boolean =>
    currentDest().startsWith("api:") &&
    providerOpenCatalog(c().provider ?? "") &&
    !providerRejected();
  /** The model the row shows: a foreign model half is an honest empty model, never metadata. */
  const pairedModel = (): string =>
    currentDest().startsWith("cli:") ? c().model : pairForDisplay(c().provider ?? "", c().model).model;
  const cliDetail = (): string => (currentDest().startsWith("cli:") ? (runtimeHealthMap()[c().runtime ?? ""]?.detail ?? "") : "").trim();

  const modelsBusy = (): boolean => {
    if (currentDest() === "default") return false;
    return currentDest().startsWith("cli:")
      ? runtimeHealthBusy()[c().runtime ?? ""] === true
      : providerModelsBusy()[c().provider ?? ""] === true;
  };
  const modelsError = (): string | null => {
    if (currentDest() === "default") return null;
    return currentDest().startsWith("cli:")
      ? runtimeHealthError()
      : (providerModelsError()[c().provider ?? ""] ?? null);
  };
  const detectModels = (): void => {
    if (currentDest() === "default") return;
    if (currentDest().startsWith("cli:")) {
      const runtime = c().runtime ?? "";
      if (runtime === "" || runtime === "default" || runtimeHealthBusy()[runtime] === true) return;
      refreshRuntimeHealth(runtime);
      return;
    }
    const provider = c().provider ?? "";
    if (provider === "" || providerModelsBusy()[provider] === true) return;
    fetchProviderModels(provider);
  };
  const pickDest = (val: string) => {
    if (isSpecialist && val === "default") {
      props.onChange({ runtime: "default", model: "", engine: "cli" });
      return;
    }
    const [kind, id] = val.split(":");
    if (!id) return;
    if (kind === "cli") {
      if (id === "default") return;
      // Changing destination invalidates the model: nothing default or first is auto-picked.
      props.onChange({
        runtime: id,
        model: "",
        ...(isSpecialist
          ? { engine: "cli", ...(c().runtime === id && c().source ? { source: c().source } : {}) }
          : { provider: c().provider || snapshot().selectedProvider }),
      });
    } else if (kind === "api") {
      const known = runtimeIds().map((row) => row.id);
      const existing = c().runtime ?? "";
      const stored = settingStr("specialistRuntime");
      const runtime = known.includes(id)
        ? id
        : existing !== "" && existing !== "default" && known.includes(existing)
          ? existing
          : stored !== "" && stored !== "default" && known.includes(stored)
            ? stored
            : known.find((row) => row !== "" && row !== "default") ?? "claude";
      props.onChange({
        provider: id,
        model: "",
        ...(isSpecialist ? { runtime, engine: "api", ...(id === "codex" && c().source ? { source: c().source } : {}) } : {}),
      });
    }
  };
  const emptyState = (): JSX.Element => {
    const cli = currentDest().startsWith("cli:");
    const detail = cli ? cliDetail() : "";
    return <EmptyNote padded text={t("providers.noModels")} detail={detail} />;
  };
  const emptyNote = (): JSX.Element => {
    const detail = cliDetail();
    return (
      <EmptyNote
        label={`target-models-empty-${props.role}-${props.index}`}
        detailLabel={`target-models-empty-detail-${props.role}-${props.index}`}
        text={t("providers.noModels")}
        detail={detail}
      />
    );
  };

  const effortProvider = (): string =>
    props.role === "specialist" && c().engine !== "api" ? (c().runtime ?? "") : (c().provider ?? "");
  const effortModel = (): string => pairedModel();
  const stableEfforts = stableEffortLevels(
    `target-${props.role}-${props.index}-effort`,
    effortProvider,
    effortModel,
    () => (isDefaultDest() ? [] : modelEffortsFor(effortProvider(), effortModel())),
    true,
  );
  const efforts = () => (isDefaultDest() ? [] : stableEfforts());
  const effortValue = (): string => resolveEffort(c().effort ?? props.defaultEffort ?? "default", efforts());

  return (
    <View class="min-w-0 gap-2 border-b border-border/50 py-3 last:border-b-0" accessibilityLabel={`target-row ${props.role} ${props.index}`}>
      <View class="min-w-0 flex-row flex-wrap items-center gap-2">
        {!props.fixed ? (
          <Text class="w-4 shrink-0 text-center text-xs tabular-nums text-muted-foreground">{String(props.index + 1)}</Text>
        ) : null}
        <View class="min-w-40 max-w-full flex-1">
          <Select
            accessibilityLabel={t("motores.target")}
            value={currentDest()}
            items={destinations()}
            onChange={(event) => {
              if (event.value !== null) pickDest(event.value);
            }}
            popupClass={selectPopup()}
            itemClass={selectItem()}
            trigger={<SelectTrigger compact value={currentDestTitle()} />}
          />
        </View>
        {providerRow() === null || (providerRow()!.credentialSource === undefined && providerRow()!.credentialState === undefined) ? null : (
          <CredentialBadges provider={() => providerRow()!} labelPrefix={`target ${props.role} ${props.index}`} />
        )}
        <View class="min-w-40 max-w-full flex-1 flex-row flex-wrap items-center gap-1.5">
          {isDefaultDest() ? (
            <View class="min-w-0 flex-1">
              <Text class="line-clamp-1 min-w-0 text-xs text-foreground" accessibilityLabel={`target-model-${props.role}-${props.index}`}>
                {inheritedOrchestrator()}
              </Text>
            </View>
          ) : (
          <View class="min-w-40 flex-1 flex-col gap-0.5">
            <View class="min-w-0 flex-row items-center gap-1.5">
              <View class="min-w-0 flex-1">
                <SearchableSelect
                  compact
                  openKey={`target-${props.role}-${props.index}-model`}
                  label={t("settings.model")}
                  value={pairedModel()}
                  options={modelOptions([models()], pairedModel() !== "" ? pairedModel() : undefined)}
                  placeholder={t("chain.modelId")}
                  empty={emptyState()}
                  onOpen={detectModels}
                  onChange={(value) => {
                    if (providerRejected()) return;
                    props.onChange({ ...c(), model: value });
                    if (!currentDest().startsWith("cli:")) detectModels();
                  }}
                />
              </View>
              <IconButton
                icon="RefreshCw"
                label={`target-load-models-${props.role}-${props.index}`}
                hint={t("providers.loadModels")}
                disabled={modelsBusy()}
                onPress={detectModels}
                boxClass="size-8"
              />
            </View>
            {catalogEmpty() || openProvider() ? (
              <CommitField
                label={t("chain.modelId")}
                value={pairedModel()}
                placeholder={t("integrations.local.modelPlaceholder")}
                width="w-full"
                onDraft={(text) => {
                  if (!providerRejected()) props.onChange({ ...c(), model: text });
                }}
                onCommit={(text) => {
                  if (!providerRejected()) props.onChange({ ...c(), model: text.trim() });
                }}
              />
            ) : null}
            {catalogEmpty() && !modelsBusy() ? emptyNote() : null}
            {modelsBusy() ? (
              <Text class="text-xs text-muted-foreground" accessibilityLabel={`target-models-busy-${props.role}-${props.index}`}>
                {t("integrations.local.working")}
              </Text>
            ) : null}
            {modelsError() === null ? null : (
              <ErrorBanner compact label={`target-models-error-${props.role}-${props.index}`} text={modelsError()!} />
            )}
          </View>
          )}
          {!isDefaultDest() && efforts().length > 0 ? (
            <View class="w-24 max-w-full shrink-0">
              <Select
                accessibilityLabel={t("settings.effort")}
                value={effortValue()}
                items={efforts().map((e) => ({ value: e, title: e }))}
                onChange={(event) => {
                  if (event.value !== null) props.onChange({ ...c(), effort: event.value });
                }}
                popupClass={selectPopup()}
                itemClass={selectItem()}
                trigger={<SelectTrigger compact value={effortValue()} />}
              />
            </View>
          ) : null}
        </View>
        {!props.fixed ? (
          <View class="ms-auto shrink-0 flex-row items-center gap-0.5">
            <IconButton icon="ChevronUp" label={t("chain.moveUp")} hint={t("chain.moveUp")} size={GLYPH_SIZE.action} disabled={props.first} onPress={props.onUp} />
            <IconButton icon="ChevronDown" label={t("chain.moveDown")} hint={t("chain.moveDown")} size={GLYPH_SIZE.action} disabled={props.last} onPress={props.onDown} />
            <IconButton icon="X" label={t("chain.remove")} hint={t("chain.remove")} size={GLYPH_SIZE.action} onPress={props.onRemove} />
          </View>
        ) : null}
      </View>
    </View>
  );
}

/**
 * Destination chain editor for orchestrator or specialist (fixed or rotation mode),
 * matching legacy `components/setup/TargetEditor.tsx`.
 */
export function TargetEditor(props: {
  role: TargetRole;
  choices: ChainTarget[];
  mode: "fixed" | "rotate";
  defaultCli: string;
  defaultEffort: string;
  onChange: (choices: ChainTarget[]) => void;
  onModeChange: (mode: "fixed" | "rotate") => void;
  title?: string;
  hint?: string;
}) {
  const fixed = () => props.mode === "fixed";
  const shown = () => (fixed() ? props.choices.slice(0, 1) : props.choices);
  const rowKeys = computed(
    () => shown().map((r) => `${r.engine ?? ""}:${r.runtime ?? ""}:${r.provider ?? ""}`),
    { equals: (a, b) => a.length === b.length && a.every((k, i) => k === b[i]) },
  );
  const hasRows = computed(() => rowKeys().length > 0);
  const label = () => props.title ?? (props.role === "orchestrator" ? t("motores.orchestrator") : t("motores.specialist"));
  const helpText = () => props.hint ?? (props.role === "orchestrator" ? t("motores.orchestratorHint") : t("motores.specialistHint"));

  const set = (i: number, next: ChainTarget) => props.onChange(shown().map((r, j) => (j === i ? next : r)));
  const move = (i: number, by: number) => {
    const next = [...shown()];
    const [row] = next.splice(i, 1);
    if (!row) return;
    next.splice(i + by, 0, row);
    props.onChange(next);
  };
  const add = () => {
    if (props.role === "specialist") {
      const cliIds = snapshot().workspaceChoices?.runtimes.map((row) => row.id) ?? snapshot().choices.specialistRuntimes;
      const rt = [props.defaultCli, ...cliIds].find((id) => id !== "" && id !== "default") ?? cliIds[0] ?? "claude";
      props.onChange([...shown(), { runtime: rt, model: "", engine: "cli" }]);
    } else {
      const p = snapshot().providers[0];
      props.onChange([...shown(), { provider: p?.id ?? snapshot().selectedProvider, model: "" }]);
    }
  };
  const chooseMode = (next: "fixed" | "rotate") => {
    props.onModeChange(next);
    if (next === "fixed" && props.choices.length > 1) props.onChange(props.choices.slice(0, 1));
  };

  return (
    <CollapsibleSection
      title={label()}
      icon="ArrowDownUp"
      info={helpText()}
      defaultOpen
      label={`target-editor ${props.role}`}
      badge={<Badge text={fixed() ? t("motores.fixed") : t("motores.rotate")} tone={fixed() ? "neutral" : "info"} />}
      contentClass="gap-2.5 border-t border-border/60 p-3"
    >
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
          <View class={`flex-row border border-border/80 bg-input p-0.5 ${round("control")}`}>
            <Button
              accessibilityLabel={`${props.role} mode fixed`}
              selected={fixed()}
              onPress={() => chooseMode("fixed")}
              class={`px-2 py-1 ${fixed() ? "bg-primary/15 text-primary" : "hover:bg-accent/50"} ${round("chip")} ${FOCUS} ${DISABLED}`}
            >
              <Text class={`text-xs ${fixed() ? "font-medium text-primary" : "text-muted-foreground"}`}>{t("motores.fixed")}</Text>
            </Button>
            <Button
              accessibilityLabel={`${props.role} mode rotate`}
              selected={!fixed()}
              onPress={() => chooseMode("rotate")}
              class={`px-2 py-1 ${!fixed() ? "bg-primary/15 text-primary" : "hover:bg-accent/50"} ${round("chip")} ${FOCUS} ${DISABLED}`}
            >
              <Text class={`text-xs ${!fixed() ? "font-medium text-primary" : "text-muted-foreground"}`}>{t("motores.rotate")}</Text>
            </Button>
          </View>
          <InfoHint label={fixed() ? t("motores.fixed") : t("motores.rotate")} text={fixed() ? t("motores.fixedHint") : t("motores.rotateHint")} />
        </View>
        {!fixed() ? (
          <ActionButton small icon="Plus" label={t("motores.add")} accessibilityLabel={`${props.role} target add`} onPress={add} />
        ) : null}
      </View>

      {!hasRows() ? (
        <View class={`min-w-0 items-start gap-2 ${insetCard()}`}>
          <Text class="text-xs text-muted-foreground">{t("motores.empty")}</Text>
          <ActionButton small icon="Plus" label={t("motores.chooseTarget")} onPress={add} />
        </View>
      ) : (
        <View class="min-w-0 py-1">
          {rowKeys().map((_, i) => (
            <DestinationRow
              role={props.role}
              index={i}
              choice={() => shown()[i] ?? { model: "" }}
              fixed={fixed()}
              first={i === 0}
              last={i === rowKeys().length - 1}
              defaultEffort={props.defaultEffort}
              onChange={(next) => set(i, next)}
              onUp={() => move(i, -1)}
              onDown={() => move(i, 1)}
              onRemove={() => props.onChange(shown().filter((_, j) => j !== i))}
            />
          ))}
        </View>
      )}
    </CollapsibleSection>
  );
}

/** Boosters (enabled plugins that boost a given goal), merged from pluginList() and snapshot().plugins. */
export interface BoosterInfo {
  id: string;
  name: string;
  version: string;
  description?: string;
  hasPanel: boolean;
  boosts: string[];
}

export function boostersForGoal(goal: string): BoosterInfo[] {
  if (!goal) return [];
  const byId = new Map<string, BoosterInfo>();
  for (const p of snapshot().plugins ?? []) {
    if (!p.enabled || !(p.boosts ?? []).includes(goal)) continue;
    byId.set(p.id, {
      id: p.id,
      name: p.name,
      version: p.version,
      description: p.description,
      hasPanel: p.panel !== undefined,
      boosts: p.boosts ?? [],
    });
  }
  for (const p of pluginList()) {
    if (!p.enabled || !(p.boosts ?? []).includes(goal)) continue;
    byId.set(p.id, {
      id: p.id,
      name: p.name,
      version: p.version,
      description: p.description,
      hasPanel: p.panel !== undefined,
      boosts: p.boosts ?? [],
    });
  }
  return [...byId.values()];
}

export function openBoosterPanel(plugin: Pick<PluginSummary, "id"> | BoosterInfo): void {
  openPanel(`plugin:${plugin.id}`);
}
