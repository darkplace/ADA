// Models extras: custom providers (Your providers + new provider form), Base URLs, Local model contexts,
// FREE chain, Local inference (boost) and Provider accounts, using the legacy ProvidersPanel structure and keys.
import { computed, effect, signal, Text, token, untracked, View, type JSX } from "nsh";
import { Button, Collapsible, Input } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import {
  commandCodeCredential,
  credentialSendMessage,
  credentialSourceText,
  isCommandCodeProvider,
  isCustomProvider,
  isOpenCodeProvider,
  localModelSelection,
  modelDraft,
  opencodeCliReady,
  providerAvailable,
  providerBusy,
  providerCredentialRejected,
  providerId,
  saveDefault,
  saveProviderKey,
  saveSettings,
  selectProvider,
  settingsError,
  settingStr,
  t,
} from "../../store";
import { customSnapshotProviders, orderedProviders, settings, snapshot } from "./models-state";
import { SettingSwitch } from "./controls";
import { CommitField, SearchableSelect, Switch, modelOptions } from "../../ui/inputs";
import { ActionButton, DISABLED, FOCUS, fmt, fullTip, IconButton, InfoHint, round } from "../../ui/kit";
import { CredentialSourceBadge } from "../../ui/credential";
import { ProviderLogo } from "../../ui/provider-glyphs";
import { Badge, EmptyState, ErrorBanner, Fact, Row, SectionCard, TonePanel } from "../../ui/surfaces";
import type { FreeHealthTarget, Provider } from "../../types";
import {
  fetchFreeChainHealth,
  freeChainBusy,
  freeChainError,
  freeChainView,
  localActionBusy,
  localActionError,
  localActionStatus,
  localModelsBusy,
  localModelsList,
  fetchProviderModels,
  providerModelsBusy,
  providerModelsError,
  providerModelsMap,
  testFreeChainTarget,
  testLocalEndpoint,
} from "../../wave4";
import { LOCAL_ENDPOINT_PLACEHOLDER } from "../../setup";

const HTTP_URL = /^https?:\/\/\S+$/i;
const WHOLE = /^\d+$/;
const ID_CHARS = /^[A-Za-z0-9_-]+$/;

export interface Custom {
  id: string;
  name: string;
  baseUrl: string;
  models?: string[];
  contextTokens?: number;
}

export const customProviders = (): Custom[] => {
  const value = settings().customProviders;
  if (!Array.isArray(value)) return [];
  const builtinIds = new Set(
    snapshot().providers.filter((provider) => !isCustomProvider(provider)).map((provider) => provider.id),
  );
  const out: Custom[] = [];
  for (const raw of value as (Custom & { efforts?: unknown })[]) {
    if (typeof raw?.id !== "string" || raw.id === "" || builtinIds.has(raw.id)) continue;
    const entry = { ...raw } as Custom & { efforts?: unknown };
    delete entry.efforts;
    out.push(entry);
  }
  return out;
};
export const record = (key: string): Record<string, unknown> => {
  const value = settings()[key];
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
};
const strings = (key: string): string[] => {
  const value = settings()[key];
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
};

/** The shell's refusal of a save, next to the card whose field it names. */
function CardError(props: { fields: string[]; label: string }) {
  return (
    <View>
      {settingsError() === null || !props.fields.includes(settingsError()?.field ?? "") ? null : (
        <View class="px-5 pb-3">
          <TonePanel tone="destructive" icon="TriangleAlert" label={props.label}>
            <Text class="text-sm text-foreground">{settingsError()?.message ?? ""}</Text>
          </TonePanel>
        </View>
      )}
    </View>
  );
}

/** A labelled text field of a draft form, with the reason a value is refused beneath it. */
function DraftField(props: {
  id?: string;
  label: string;
  value: string;
  problem: string | null;
  help?: string;
  disabled?: boolean;
  masked?: boolean;
  placeholder?: string;
  onChange: (value: string) => void;
}) {
  const aria = props.id ?? props.label;
  return (
    <View class="gap-1">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Input
        accessibilityLabel={aria}
        value={props.value}
        masked={props.masked === true}
        disabled={props.disabled === true}
        placeholder={props.placeholder ?? ""}
        onChange={(e) => props.onChange(e.value)}
        class={`border bg-background px-3 py-1.5 text-sm text-foreground focus:border-primary ${props.problem === null ? "border-border" : "border-destructive"} ${round("control")}`}
      />
      {props.help === undefined ? null : <Text class="text-xs text-muted-foreground">{props.help}</Text>}
      {props.problem === null ? null : <ErrorBanner compact label={`${aria} problem`} text={props.problem} />}
    </View>
  );
}

const btn = `border border-border px-3 py-1 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`;

// ---- Your providers ---------------------------------------------------------------------------

const customId = (typed: string): string => (typed.startsWith("custom:") ? typed : `custom:${typed}`);
const slugifyProviderId = (name: string): string =>
  name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "");

let addProviderTrigger: (() => void) | null = null;

/** Opens the custom-provider form inside Your providers (wired from the Providers header + Add). */
export function openNewCustomProvider(): void {
  addProviderTrigger?.();
}

export function CustomProviderNameSetting() {
  return (
    <Row label={t("np.name")} help={t("providers.customHint")}>
      <CommitField
        label={t("np.name")}
        value={typeof settings().customProviderName === "string" ? (settings().customProviderName as string) : ""}
        width="w-64"
        validate={(text) => (text !== "" && [...text].length <= 200 ? null : t("main.error.taskNameEmpty"))}
        onCommit={(text) => saveSettings({ customProviderName: text })}
      />
    </Row>
  );
}

export function YourProviders(props?: {
  expandedId?: () => string | null;
  onToggleExpand?: (id: string) => void;
  renderInline?: (id: string) => JSX.Element;
}) {
  const open = signal(false);
  const formAdvancedOpen = signal(false);
  const editing = signal<string | null>(null);
  const fId = signal("");
  const fName = signal("");
  const fUrl = signal("");
  const fKey = signal("");
  const fContext = signal("");
  const problems = signal<{ id: string | null; baseUrl: string | null }>({ id: null, baseUrl: null });

  const show = (id: string | null, name: string, baseUrl: string, contextTokens?: number) => {
    problems.set({ id: null, baseUrl: null });
    editing.set(id);
    fId.set(id ?? "");
    fName.set(name);
    fUrl.set(baseUrl);
    fKey.set("");
    fContext.set(contextTokens === undefined ? "" : String(contextTokens));
    formAdvancedOpen.set(false);
    open.set(true);
  };
  addProviderTrigger = () => show(null, "", "");

  const submit = () => {
    const typed = fId().trim() || slugifyProviderId(fName());
    const rawId = typed.replace(/^custom:/, "");
    const id = editing() ?? customId(typed);
    const url = fUrl().trim();
    const builtinIds = new Set(
      snapshot().providers.filter((provider) => !isCustomProvider(provider)).map((provider) => provider.id),
    );
    const builtinCollision = builtinIds.has(typed) || builtinIds.has(rawId) || builtinIds.has(id);
    const known = new Set([...customProviders().map((p) => p.id), ...snapshot().providers.map((p) => p.id)]);
    const idProblem =
      editing() !== null
        ? builtinCollision
          ? t("providers.builtinIdError")
          : null
        : typed === ""
          ? t("main.error.taskNameEmpty")
          : !ID_CHARS.test(rawId)
            ? t("main.error.taskNameEmpty")
            : builtinCollision
              ? t("providers.builtinIdError")
              : known.has(id)
                ? t("main.error.taskNameEmpty")
                : null;
    const urlProblem = url === "" ? t("providers.endpointMissing") : HTTP_URL.test(url) ? null : t("integrations.local.problem.endpoint");
    problems.set({ id: idProblem, baseUrl: urlProblem });
    if (idProblem !== null) formAdvancedOpen.set(true);
    if (idProblem !== null || urlProblem !== null) return;
    const name = fName().trim() === "" ? id : fName().trim();
    const existing = customProviders().find((p) => p.id === id);
    const parsedContext = WHOLE.test(fContext().trim()) && Number(fContext().trim()) >= 1 ? Number(fContext().trim()) : undefined;
    const entry = (): Custom => {
      const rest: Record<string, unknown> = existing === undefined ? { id, name, baseUrl: url, models: [] } : { ...existing };
      delete rest.efforts;
      return {
        ...(rest as unknown as Custom),
        id: existing?.id ?? id,
        name,
        baseUrl: url,
        models: existing?.models ?? [],
        ...(parsedContext === undefined ? {} : { contextTokens: parsedContext }),
      };
    };
    saveSettings({
      customProviders:
        existing === undefined
          ? [...customProviders(), entry()]
          : customProviders().map((p) => (p.id === id ? entry() : p)),
    });
    const typedKey = fKey().trim();
    fKey.set("");
    if (typedKey !== "") saveProviderKey(id, typedKey);
    open.set(false);
  };

  const orderedRows = computed(() => {
    const stored = customProviders();
    const snaps = customSnapshotProviders();
    const byId = new Map<string, { stored?: Custom; snap?: (typeof snaps)[number] }>();
    for (const item of stored) byId.set(item.id, { stored: item });
    for (const item of snaps) {
      const entry = byId.get(item.id);
      if (entry !== undefined) entry.snap = item;
      else byId.set(item.id, { snap: item });
    }
    return [...byId.entries()].map(([id, entry]) => ({
      id,
      name: entry.snap?.label || entry.stored?.name || id,
      baseUrl: entry.snap?.baseUrl || entry.stored?.baseUrl || "",
      models: entry.snap?.models ?? entry.stored?.models ?? [],
      contextTokens: entry.snap?.contextTokens ?? entry.stored?.contextTokens,
      snap: entry.snap,
      inStored: entry.stored !== undefined,
    }));
  }, { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) });

  return (
    <SectionCard
      title={t("providers.yours")}
      icon="boxes"
      info={t("providers.yoursInfo")}
      action={
        <Button accessibilityLabel="Add provider" onPress={() => show(null, "", "")} class={btn}>
          <Text class="text-xs text-foreground">{`+ ${t("common.add")}`}</Text>
        </Button>
      }
    >
      <CustomProviderNameSetting />
      {orderedRows().length === 0 && !open() ? (
        <View class="border-t border-border p-4">
          <EmptyState icon="Plug" text={t("providers.empty")} label="custom-providers-empty" help={t("providers.emptyHint")} />
        </View>
      ) : null}
      {orderedRows().map((p) => {
        const active = snapshot().selectedProvider === p.id;
        const expanded = () => (props?.expandedId ? props.expandedId() === p.id : providerId() === p.id);
        const rejected = (): boolean => p.snap !== undefined && providerCredentialRejected(p.snap);
        const keyTone = rejected() ? "warning" : p.snap?.hasKey === true ? "success" : p.snap?.keyRequired ? "warning" : "neutral";
        const keyText =
          p.snap === undefined
            ? t("providers.keyNotRequired")
            : rejected()
              ? t("credentials.state.rejected")
              : p.snap.hasKey === true
                ? t("providers.keySaved")
                : p.snap.keyRequired
                  ? t("providers.keyMissing")
                  : t("providers.keyNotRequired");
        const canUseProvider = (): boolean => {
          const snapProvider = p.snap;
          if (snapProvider === undefined || !providerAvailable(snapProvider)) return false;
          const chosen = modelDraft().trim();
          if (chosen === "") return false;
          return [...(snapProvider.models ?? []), ...(providerModelsMap()[p.id] ?? [])].includes(chosen);
        };
        const useHint = (): string =>
          p.snap !== undefined && providerCredentialRejected(p.snap)
            ? credentialSendMessage(p.snap) || t("providers.rejectedHint")
            : p.snap === undefined || !providerAvailable(p.snap)
              ? t("providers.saveUnavailableHint")
              : t("providers.saveModelHint");
        return (
          <View class="border-t border-border" accessibilityLabel={`custom provider ${p.id}`}>
            <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2 px-4 py-2.5">
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
                <ProviderLogo provider={p.id} size={GLYPH_SIZE.logo} tone="neutral" />
                <Text class="line-clamp-1 min-w-0 text-sm font-medium text-foreground">{p.name}</Text>
                {active ? <Badge tone="info" text={t("providers.inUse")} /> : null}
                <Badge tone={keyTone} text={keyText} label={`key-badge ${p.id}`} />
                {p.snap === undefined || (p.snap.credentialSource === undefined && p.snap.credentialState === undefined) ? null : (
                  <CredentialSourceBadge provider={() => p.snap!} label={`credential-source ${p.id}`} />
                )}
              </View>
              <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
                {active ? null : (
                  <ActionButton
                    small
                    label={t("providers.use")}
                    accessibilityLabel={`use ${p.id}`}
                    disabled={providerBusy() !== null || !canUseProvider()}
                    hint={canUseProvider() ? undefined : useHint()}
                    onPress={() => {
                      if (p.snap === undefined) return;
                      selectProvider(p.id);
                      saveDefault();
                    }}
                  />
                )}
                {p.snap === undefined ? null : (
                  <Button
                    accessibilityLabel={`provider ${p.id}`}
                    selected={expanded()}
                    onPress={() => {
                      if (props?.onToggleExpand) props.onToggleExpand(p.id);
                      else selectProvider(p.id);
                    }}
                    class={btn}
                    selectedStyle={{ borderColor: token("primary") }}
                  >
                    <Text class="text-xs text-foreground">{t("providers.configure")}</Text>
                  </Button>
                )}
                <Button
                  accessibilityLabel={`Edit ${p.id}`}
                  onPress={() => show(p.id, p.name, p.baseUrl, p.contextTokens)}
                  class={btn}
                >
                  <Text class="text-xs text-foreground">{p.snap !== undefined ? t("providers.edit") : t("providers.configure")}</Text>
                </Button>
                {!p.inStored ? null : (
                  <Button
                    accessibilityLabel={`Remove ${p.id}`}
                    onPress={() => {
                      saveSettings({ customProviders: customProviders().filter((other) => other.id !== p.id) });
                      if (editing() === p.id) open.set(false);
                    }}
                    class={`border border-destructive px-3 py-1 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
                  >
                    <Text class="text-xs text-destructive">{t("common.delete")}</Text>
                  </Button>
                )}
              </View>
            </View>
            {p.snap !== undefined && expanded() && props?.renderInline ? props.renderInline(p.id) : null}
          </View>
        );
      })}
      {!open() ? null : (
        <View class="gap-2 border-t border-border px-4 py-3" accessibilityLabel="custom-provider-form">
          <Text class="text-sm font-semibold text-foreground">{t("providers.newProvider")}</Text>
          <DraftField id="Provider name" label={t("np.name")} value={fName()} problem={null} onChange={(v) => fName.set(v)} />
          <DraftField id="Provider base URL" label={t("settings.baseUrl")} value={fUrl()} problem={problems().baseUrl} onChange={(v) => fUrl.set(v)} />
          <DraftField id="Custom provider API key" label={t("providers.apiKey")} value={fKey()} masked problem={null} onChange={(v) => fKey.set(v)} />
          <Collapsible
            open={formAdvancedOpen()}
            reveal
            class={`border border-border/60 bg-background/30 ${round("control")}`}
            content={
              <View class="gap-2 border-t border-border/60 p-3" accessibilityLabel="custom-provider-advanced">
                <DraftField
                  id="Provider id"
                  label={t("providers.newProvider")}
                  value={fId()}
                  disabled={editing() !== null}
                  help={t("providers.customHint")}
                  problem={problems().id}
                  onChange={(v) => fId.set(v)}
                />
                <DraftField id="Provider context" label={t("providers.context")} value={fContext()} problem={null} onChange={(v) => fContext.set(v)} />
              </View>
            }
          >
            <Button
              accessibilityLabel="custom-provider-advanced-toggle"
              selected={formAdvancedOpen()}
              onPress={() => formAdvancedOpen.set(!formAdvancedOpen())}
              class={`w-full flex-row items-center justify-between gap-2 px-3 py-2 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
            >
              <View class="flex-row items-center gap-2">
                <Glyph name={formAdvancedOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="text-xs font-medium text-foreground">{t("asset.advanced")}</Text>
              </View>
            </Button>
          </Collapsible>
          <View class="flex-row gap-2">
            <Button accessibilityLabel="Save provider" onPress={submit} class={`bg-primary px-4 py-2 hover:opacity-90 ${round("control")} ${FOCUS} ${DISABLED}`}>
              <Text class="text-sm text-primary-foreground">{t("common.save")}</Text>
            </Button>
            <Button accessibilityLabel={t("common.cancel")} onPress={() => open.set(false)} class={`border border-border px-4 py-2 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}>
              <Text class="text-sm text-foreground">{t("common.cancel")}</Text>
            </Button>
          </View>
        </View>
      )}
      <CardError fields={["customProviders", "customProviderName"]} label="custom-providers-error" />
    </SectionCard>
  );
}

// ---- Base URLs --------------------------------------------------------------------------------
// The editable base URL lives inside the detail of each provider that admits it.

// ---- FREE chain -------------------------------------------------------------------------------

const FREE_LABEL: Record<string, string> = {
  primary: "smFreePrimary",
  "openrouter-free": "smFreeOpenrouter",
  local: "smFreeLocal",
};
const FREE_STATUS: Record<string, { key: string; tone: "success" | "warning" | "bad" | "neutral" }> = {
  ok: { key: "common.ready", tone: "success" },
  ready: { key: "common.ready", tone: "success" },
  failed: { key: "builder.failed", tone: "bad" },
  unknown: { key: "free.status.unknown", tone: "neutral" },
  disabled: { key: "common.none", tone: "neutral" },
  "no-key": { key: "providers.keyMissing", tone: "warning" },
  unreachable: { key: "builder.failed", tone: "bad" },
  "key-rejected": { key: "builder.failed", tone: "bad" },
  quota: { key: "usage.quotaUnavailable", tone: "warning" },
  "rate-limited": { key: "usage.quotaUnavailable", tone: "warning" },
  "model-missing": { key: "builder.failed", tone: "bad" },
  cooling: { key: "settings.freeHealthCooling", tone: "warning" },
};
/** Statuses where an active "Use in chain" toggle would contradict the row. */
const FREE_FAILED_STATUS = new Set(["failed", "disabled", "no-key", "unreachable", "key-rejected", "model-missing"]);

const formatFreeTime = (at?: number) => (at && at > 0 ? new Date(at).toLocaleTimeString() : "—");

const freeStatusText = (probe?: FreeHealthTarget): string => {
  if (probe?.status === "cooling") return fmt(t("settings.freeHealthCooling"), { when: formatFreeTime(probe.cooldownUntil) });
  const st = FREE_STATUS[probe?.status ?? "unknown"] ?? FREE_STATUS.unknown!;
  return t(st.key);
};

const freeStatusTone = (probe?: FreeHealthTarget): "success" | "warning" | "bad" | "neutral" =>
  (FREE_STATUS[probe?.status ?? "unknown"] ?? FREE_STATUS.unknown!).tone;

/** The filename/model tail of a long local target (`local:hf:AtomicChat/...` never printed whole). */
const shortFreeName = (value: string): string => {
  const trimmed = value.trim();
  if (trimmed === "") return "";
  const path = trimmed.replace(/\\/g, "/").split("/").pop() ?? trimmed;
  const tail = path.includes(":") ? path.slice(path.lastIndexOf(":") + 1) : path;
  return tail.trim() || path.trim();
};

const freeRowLabel = (id: string, probe?: FreeHealthTarget): string => {
  const known = FREE_LABEL[id] === undefined ? "" : t(FREE_LABEL[id]!);
  const local = id === "local" || probe?.provider === "local" || (probe?.label ?? "").startsWith("local:");
  if (local) {
    const short = shortFreeName(probe?.model ?? "") || shortFreeName((probe?.label ?? "").replace(/^local:/, ""));
    return short !== "" ? short : t("smFreeLocal");
  }
  if (known !== "") return known;
  const label = probe?.label ?? id;
  return label.length > 56 ? shortFreeName(label) : label;
};

const freeRowDetail = (probe: FreeHealthTarget | undefined): string =>
  probe
    ? [
        probe.baseUrl && probe.model ? `${probe.baseUrl} · ${probe.model}` : probe.model ?? probe.baseUrl ?? "",
        probe.latencyMs !== undefined ? `${probe.latencyMs} ms` : "",
        probe.status === "cooling" && probe.cooldownUntil
          ? fmt(t("settings.freeHealthCooling"), { when: formatFreeTime(probe.cooldownUntil) })
          : probe.error || probe.detail || fmt(t("settings.freeHealthChecked"), { when: formatFreeTime(probe.checkedAt) }),
      ]
        .filter(Boolean)
        .join(" · ")
    : "";

export function FreeChain() {
  const freeOff = (): boolean => settings().freeModeEnabled === false;
  const order = (): string[] => {
    const stored = Array.isArray(settings().freeChainOrder) ? strings("freeChainOrder") : [];
    return stored.length > 0 ? stored : (freeChainView()?.targets ?? []).map((item) => item.id);
  };
  const disabled = (): string[] => strings("freeChainDisabled");
  const move = (at: number, delta: number) => {
    const next = [...order()];
    const to = at + delta;
    if (to < 0 || to >= next.length) return;
    [next[at], next[to]] = [next[to], next[at]];
    saveSettings({ freeChainOrder: next });
  };
  const targetsById = () => new Map((freeChainView()?.targets ?? []).map((item) => [item.id, item] as const));

  effect(() => {
    untracked(() => {
      if (!freeOff() && freeChainView() === null && freeChainBusy() === "") fetchFreeChainHealth();
    });
  });

  return (
    <SectionCard title={t("settings.freeChain")} icon="network" info={t("settings.freeChainInfo")}>
      {freeOff() ? (
        <View class="border-t border-border px-4 py-3" accessibilityLabel="free-chain-off">
          <Text class="text-xs text-muted-foreground">{t("settings.freeHealthOff")}</Text>
        </View>
      ) : (
        <>
          <View class="flex-row flex-wrap items-center justify-end gap-2 border-t border-border px-4 py-2">
            <ActionButton
              small
              icon="RefreshCw"
              label={t("settings.freeHealthRefresh")}
              accessibilityLabel="free-health-refresh"
              disabled={freeChainBusy() === "all"}
              onPress={() => fetchFreeChainHealth()}
            />
          </View>
          {order().map((id, i) => {
            const probe = targetsById().get(id);
            const failed = probe !== undefined && FREE_FAILED_STATUS.has(probe.status);
            const shortLabel = freeRowLabel(id, probe);
            const fullLabel = [probe?.label, probe?.model].filter(Boolean).join(" · ") || shortLabel;
            const detail = freeRowDetail(probe);
            return (
              <View class="gap-1.5 border-t border-border px-4 py-2.5" accessibilityLabel={`free target ${id}`}>
                <View class="flex-row flex-wrap items-center gap-2">
                  <View class="min-w-0 flex-1" tooltip={fullTip(fullLabel)}>
                    <Text class="line-clamp-1 min-w-0 text-sm text-foreground">{shortLabel}</Text>
                  </View>
                  <Badge text={freeStatusText(probe)} tone={freeStatusTone(probe)} />
                  <ActionButton
                    small
                    icon="Activity"
                    label={t("settings.freeHealthTest")}
                    accessibilityLabel={`free-health-test-${id}`}
                    disabled={freeChainBusy() !== ""}
                    onPress={() => testFreeChainTarget(id, probe?.provider, probe?.model)}
                  />
                  <Button accessibilityLabel={`Move up ${id}`} disabled={i === 0} onPress={() => move(i, -1)} class={`${btn} ${FOCUS} ${DISABLED}`}>
                    <Text class="text-xs text-foreground">↑</Text>
                  </Button>
                  <Button accessibilityLabel={`Move down ${id}`} disabled={i === order().length - 1} onPress={() => move(i, 1)} class={`${btn} ${FOCUS} ${DISABLED}`}>
                    <Text class="text-xs text-foreground">↓</Text>
                  </Button>
                  <Switch
                    accessibilityLabel={`Use in the chain ${id}`}
                    checked={!failed && !disabled().includes(id)}
                    disabled={failed}
                    onChange={(on) => saveSettings({ freeChainDisabled: on ? disabled().filter((other) => other !== id) : [...disabled().filter((other) => other !== id), id] })}
                  />
                </View>
                {detail === "" ? null : (
                  <Text class="font-mono text-xs text-muted-foreground">{detail}</Text>
                )}
              </View>
            );
          })}
          {freeChainError() ? <ErrorBanner text={freeChainError()!} compact /> : null}
          <CardError fields={["freeChainOrder", "freeChainDisabled"]} label="free-chain-error" />
        </>
      )}
    </SectionCard>
  );
}

// ---- Local endpoint ---------------------------------------------------------------------------

/** A text field of the local endpoint that saves on its own: `check` refuses a value, empty is allowed. */
function LocalText(props: {
  id: string;
  field: string;
  label: string;
  placeholder?: string;
  check?: (text: string) => string | null;
  onDraft?: (text: string) => void;
}) {
  const value = (): string => (typeof settings()[props.field] === "string" ? (settings()[props.field] as string) : "");
  return (
    <Row label={props.label}>
      <CommitField
        label={props.id}
        value={value()}
        placeholder={props.placeholder}
        width="w-64"
        validate={props.check}
        onDraft={props.onDraft}
        onCommit={(text) => saveSettings({ [props.field]: text })}
      />
    </Row>
  );
}

function localEngineModels(providerId: string): string[] {
  const list = providerModelsMap()[providerId];
  return Array.isArray(list) ? list : [];
}

export function LocalBoost() {
  const endpointDraft = signal<string | null>(null);
  const detectError = signal<string | null>(null);
  const localPick = signal<string | null>(null);
  const endpoint = (): string => (endpointDraft() ?? settingStr("localEndpoint")).trim();
  effect(() => {
    untracked(() => {
      const value = settingStr("localEndpoint").trim();
      const fetched = providerModelsMap()["local"];
      if (value !== "" && fetched === undefined && providerModelsBusy()["local"] !== true && (providerModelsError()["local"] ?? null) === null) {
        fetchProviderModels("local", value);
      }
    });
  });
  let observedLocalSelection = (() => {
    const snap = snapshot();
    return snap.selectedProvider === "local" ? snap.selectedModel.trim() : "";
  })();
  effect(() => {
    const snap = snapshot();
    const selected = snap.selectedProvider === "local" ? snap.selectedModel.trim() : "";
    untracked(() => {
      if (selected !== observedLocalSelection) {
        observedLocalSelection = selected;
        localPick.set(null);
      }
    });
  });
  const models = (): string[] => localEngineModels("local");
  const currentModel = (): string => localPick() ?? localModelSelection();
  const chooseModel = (model: string): void => {
    localPick.set(model);
    saveSettings({ localModel: model });
  };
  const selected = (id: string): boolean => currentModel() === id;
  const busy = (): boolean => providerModelsBusy()["local"] === true;
  const errorText = (): string | null => detectError() ?? providerModelsError()["local"] ?? null;
  const detect = () => {
    if (busy()) return;
    const value = endpoint();
    if (value === "") {
      detectError.set(t("providers.endpointMissing"));
      return;
    }
    if (!HTTP_URL.test(value)) {
      detectError.set(t("integrations.local.problem.endpoint"));
      return;
    }
    if (value !== settingStr("localEndpoint").trim()) saveSettings({ localEndpoint: value });
    detectError.set(null);
    endpointDraft.set(null);
    fetchProviderModels("local", value);
  };

  return (
    <View class="-mx-5 min-w-0 gap-0 border-t border-border/60" accessibilityLabel="local-boost">
      <View class="min-w-0 flex-row items-center gap-1.5 px-5 pt-3 pb-2">
        <Text class="text-sm font-semibold text-foreground">{t("integrations.local.title")}</Text>
        <InfoHint label={t("integrations.local.title")} text={t("settings.help.localBoost")} />
      </View>
      <SettingSwitch field="localBoostEnabled" label={t("integrations.local.enable")} />
      <LocalText
        id="Local endpoint"
        field="localEndpoint"
        label={t("integrations.local.endpoint")}
        placeholder={LOCAL_ENDPOINT_PLACEHOLDER}
        check={(text) => (text === "" || HTTP_URL.test(text) ? null : t("integrations.local.problem.endpoint"))}
        onDraft={(text) => endpointDraft.set(text)}
      />
      <Row label={t("integrations.local.model")}>
        <View class="min-w-0 w-64 max-w-full flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <SearchableSelect
              compact
              openKey="local-model"
              label="Local model"
              value={currentModel()}
              options={modelOptions(
                [
                  models(),
                  localModelsList().map((model) => model.id),
                  snapshot().providers.find((p) => p.id === "local")?.models ?? [],
                ],
                currentModel(),
              )}
              placeholder={t("integrations.local.modelPlaceholder")}
              onChange={(model) => chooseModel(model)}
            />
          </View>
          <IconButton
            icon="RefreshCw"
            label="local-model-load-models"
            hint={t("integrations.local.detect")}
            disabled={busy() || localModelsBusy()}
            onPress={detect}
            boxClass="size-8"
          />
        </View>
      </Row>

      <View class="gap-2 border-t border-border px-5 py-3" accessibilityLabel="local-models-catalog">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-medium text-foreground">{t("models.models")}</Text>
          <IconButton
            icon="RefreshCw"
            label="local-models-refresh"
            hint={t("providers.loadModels")}
            disabled={busy()}
            onPress={detect}
            boxClass="size-8"
          />
        </View>
        {models().length === 0 ? (
          <Text class="text-xs text-muted-foreground">{t("providers.noModels")}</Text>
        ) : (
          <View class="gap-1.5">
            {models().map((m, idx) => (
              <View class={`flex-row flex-wrap items-center gap-2 border border-border/60 bg-background/40 p-2 ${round("control")}`} accessibilityLabel={`local-model-row-${idx}`}>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="line-clamp-1 font-mono text-xs text-foreground">{m}</Text>
                </View>
                <ActionButton
                  small
                  label={selected(m) ? t("integrations.local.selected") : t("integrations.local.use")}
                  accessibilityLabel={`local-model-use-${idx}`}
                  disabled={selected(m)}
                  onPress={() => chooseModel(m)}
                />
              </View>
            ))}
          </View>
        )}
        {busy() ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel="local-models-busy">
            {t("integrations.local.working")}
          </Text>
        ) : null}
        {errorText() === null ? null : <ErrorBanner text={errorText()!} compact label="local-models-error" />}
      </View>

      <View class="flex-row flex-wrap items-center gap-2 border-t border-border px-5 py-3" accessibilityLabel="local-boost-actions">
        <ActionButton
          small
          icon="Activity"
          label={t("common.test")}
          accessibilityLabel="local-boost-test"
          disabled={localActionBusy() !== ""}
          onPress={() => testLocalEndpoint()}
        />
        {localActionBusy() ? <Text class="text-xs text-muted-foreground">{t("integrations.local.working")}</Text> : null}
        {localActionStatus() ? <Text class="text-xs text-foreground">{localActionStatus()}</Text> : null}
      </View>
      {localActionError() ? (
        <View class="px-5 pb-3">
          <ErrorBanner text={localActionError()!} compact />
        </View>
      ) : null}

      <CardError
        fields={["localBoostEnabled", "localEndpoint", "localModel"]}
        label="local-boost-error"
      />
    </View>
  );
}

// ---- Provider accounts ------------------------------------------------------------------------

export function ProviderAccounts() {
  const status = (p: Provider): string => {
    const source = credentialSourceText(p.credentialSource);
    const suffix = source === "" ? "" : ` · ${source}`;
    if (providerCredentialRejected(p)) {
      return `${t("credentials.state.rejected")}${suffix}`;
    }
    if (isCommandCodeProvider(p.id)) {
      return `${commandCodeCredential(p) ? t("common.ready") : t("commandcode.credentialMissing")}${suffix}`;
    }
    const key = p.hasKey === true ? t("providers.keySaved") : p.keyRequired || isOpenCodeProvider(p.id) ? t("providers.keyMissing") : t("providers.keyNotRequired");
    if (isOpenCodeProvider(p.id)) {
      return `${key} · ${opencodeCliReady(p) ? t("opencode.cliReady") : t("opencode.cliMissing")}${suffix}`;
    }
    return `${key}${suffix}`;
  };
  const keyring = () => snapshot().keyringStatus;
  return (
    <SectionCard title={t("settings.providerAccounts")} icon="shield" info={t("settings.providerAccountsInfo")}>
      <Fact label={t("tui.key.keys")} value={`${keyring().backend} · ${keyring().available ? t("usage.available") : t("usage.quotaUnavailable")}`} />
      {orderedProviders().map((p) => (
        <Fact label={p.label} value={status(p)} />
      ))}
    </SectionCard>
  );
}
