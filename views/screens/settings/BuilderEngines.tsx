// Builder, Integrations, Assets and Plugins: real controls over the stored settings document
// (`builderDefaults`, `integrations`, `mediaEngines`, `mediaWorkflows`, the plugin registry fields,
// Jev, local boost). Nested objects are posted whole, built from the current document, so a key
// this page does not know (another integration, its `tools`) is carried back unchanged; the
// shell deep-merges on top. Context7 and the asset provider keys are masked forms over the
// keyring (`ada.secret.key.*`), never the settings document. The Builder card shows the own
// harness's backend (`builder.backend.status`, refreshed with `builder.backend.status`) and the
// detected agents (`builder.backend.detected`, else `detection.agents`); choosing one posts
// `builder.backend.configure`. It starts no builds and no health check is faked.
// Integrations carry a state pill and a Test button each (`integrations.check {id}`, answered by
// `integrations.status`): the first mount of this page in a session checks SearXNG, Context7,
// IDA Pro and REA once (`checkIntegrationsOnOpen`); Test repeats on demand. An id the shell has not
// answered for reads "Checking…" or "Not checked". The Jev Test posts
// `integrations.jev.test` and draws the `integrations.jev.test` event in the legacy's words: the
// provider that answered, its model and latency, or why nobody did.
//
// Assets reads the card through the shell (`assets.gpu.status`, whose answer is the same shape:
// total, used and free MiB, and the processes holding it with the MiB each one holds) whenever
// the section opens, and offers the one action the legacy card offered: `assets.gpu.release` asks
// the local model server and ComfyUI to give it back and answers with a fresh reading, which is
// what the panel draws — no second probe. With no GPU driver the card says so and shows the
// driver's reason; it never invents a number. Each media engine (ComfyUI, Piper, Whisper) has a
// Test button that posts `assets.engine.test {engine, url, model}` with the value of the form's
// draft, not the saved setting, as the legacy button probes the input (`MediaEngines.tsx:64-76`),
// so an endpoint can be checked before it is saved. The answer is a status (`ready`, `unreachable`,
// `failed`, `not-installed`, `not-local`, `no-url`, `invalid-url`): Ready or No answer, with the
// reason underneath in the legacy's own words. An answer this page does not know is not drawn.
import { effect, host, openUrl, platform, Scroll, signal, Text, token, untracked, View, type JSX } from "nsh";
import { Button, Collapsible, Input, Select } from "nsh/base";
import {
  checkIntegration,
  checkIntegrationsOnOpen,
  clearSecret,
  detection,
  integrationActionBusy,
  integrationActionResult,
  integrationChecking,
  integrationStatus,
  reaDetailFrom,
  reaReadyFrom,
  runIntegrationAction,
  saveSettings,
  screen,
  secretBusy,
  secretDrafts,
  secretError,
  secretPresence,
  setSecret,
  settings,
  settingBool,
  settingsSection,
  settingStr,
  snapshot,
  t,
  type SecretSlot,
} from "../../store";
import { ChipGroup, CommitField, NumberStepField, SearchableSelect, SelectTrigger, SegmentedChoice, Switch, SwitchRow, modelOptions, selectItem, selectPopup } from "../../ui/inputs";
import { round, type MarkName, ActionButton, DISABLED, FOCUS, HintBox, IconButton, InfoHint, scopedTrack, Tip, fmt, fullTip } from "../../ui/kit";
import { Meter } from "../../ui/data";
import { Badge, CollapsibleSection, EmptyState, ErrorBanner, Fact, Row, SectionCard, Stat, TonePanel } from "../../ui/surfaces";
import { ConfirmDialog } from "../../ui/overlays";
import { GLYPH_SIZE, Glyph, GlyphTile, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import {
  builderBackendError, builderBackendMatches, builderBackendPicked, builderBackendRefreshing,
  builderBackendRows, builderBackendState, configureBuilderBackend, findBuilderBackendRow,
  refreshBuilderBackend, type BuilderBackendRow,
} from "../../builder-backend";
import {
  applyPluginUpdate,
  askRemovePlugin,
  cancelPluginConfirm,
  capabilityLines,
  checkPluginUpdate,
  clearPluginSecret,
  confirmPlugin,
  flightKey,
  installFromFolder,
  installFromRegistry,
  openPluginConfig,
  openPluginPanel,
  openPluginsPage,
  pickPluginFolder,
  pluginBusy,
  pluginConfigOpen,
  pluginConfigStatus,
  pluginConfigs,
  pluginConfirm,
  pluginDetails,
  pluginError,
  pluginFolder,
  pluginList,
  pluginListed,
  pluginListError,
  pluginLogs,
  pluginNotice,
  pluginPicking,
  pluginServerErrors,
  pluginTests,
  pluginUpdateOutcomes,
  pluginUpdates,
  pluginUsage,
  refreshPlugins,
  registryEntries,
  registryOpen,
  registryQuery,
  requestPluginConfig,
  runPluginTest,
  savePluginConfig,
  searchRegistry,
  showPluginLogs,
  startPluginServer,
  togglePlugin,
  togglePluginDetails,
  type InstalledPlugin,
  type PluginConfigPatch,
  type PluginConfigSecret,
  type PluginConfigView,
  type PluginSettingField,
  type PluginSettingOption,
  type PluginSettingWhen,
  type PluginServiceUsage,
  type PluginUpdateOutcome,
  type PluginUpdateState,
  type PromptEntry,
  type RegistryEntry,
} from "../../plugins";
import { SegmentedTabs } from "../../ui/inputs";
import {
  installSculta,
  refreshScultaStatus,
  scultaActionResult,
  scultaInstallBusy,
  scultaStatus,
  scultaStatusChecking,
  scultaVerifyBusy,
  verifySculta,
} from "../../sculta";
import { InlineSlider, SettingSelect, SettingSwitch, jevLabel } from "./controls";
import { EngineStatus, IdleStopField } from "../../ui/engine-lifecycle";
import {
  cancelToolingAdmin,
  confirmToolingAdmin,
  fetchJevDecisionModels,
  fetchToolingStatus,
  installTooling,
  jevDecisionModels,
  jevDecisionModelsBusy,
  jevDecisionModelsError,
  toolingActionBusy,
  toolingActionDetail,
  toolingActionError,
  toolingAdmin,
  toolingPhaseLabel,
  toolingProgress,
  toolingRecommendedBusy,
  toolingStatusBusy,
  toolingStatusError,
  toolingStatusLoaded,
  toolingTools,
  refreshToolingDetection,
  verifyTooling,
} from "../../wave4";
import type { DetectionEngine, DetectionToolchain, EngineId, EngineTest, EngineTestState, GpuHolder, GpuStatus, IntegrationStatus, JevStatus, PluginHookInfo, PluginSummary, ToolingTool } from "../../types";
import { TracePanel } from "../panels/TracePanel";
import { FreeChain } from "./ModelsExtras";
import { ResourceCatalog } from "./RuntimeHealth";

type Obj = Record<string, unknown>;

const obj = (value: unknown): Obj => (typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Obj) : {});
const str = (value: unknown, fallback = ""): string => (typeof value === "string" ? value : fallback);
const num = (value: unknown): number | undefined => (typeof value === "number" && Number.isFinite(value) ? value : undefined);
const URL_OK = /^https?:\/\/\S+$/;
const urlProblem = (text: string): string | null => (text === "" || URL_OK.test(text) ? null : t("np.urlInvalid"));

/** HTTP is private only when its destination is an explicit loopback host. */
export function insecureRemoteHttp(value: string): boolean {
  if (!/^http:\/\//i.test(value)) return false;
  const authority = value.slice(7).split(/[/?#]/)[0].split("@").at(-1) ?? "";
  const hostname = (authority.startsWith("[") ? authority.slice(0, authority.indexOf("]") + 1) : authority.split(":")[0]).toLowerCase();
  if (hostname === "localhost" || hostname === "localhost." || hostname === "[::1]" || hostname === "[0:0:0:0:0:0:0:1]") return false;
  const octets = hostname.split(".");
  return !(octets.length === 4 && octets[0] === "127" && octets.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255));
}

function HttpWarning(props: { url: string; id: string }) {
  return <View>{insecureRemoteHttp(props.url) ? <View class="px-5 pb-3"><TonePanel tone="warning" icon="TriangleAlert" label={`http-warning-${props.id}`}><Text class="text-xs text-foreground">{t("remoteHttpWarning")}</Text></TonePanel></View> : null}</View>;
}

// ---- Secrets ----------------------------------------------------------------------------------


/** A masked key form for one allowed secret slot. The stored value is never read or shown. */
export function SecretRow(props: { slot: SecretSlot; label: string; top?: boolean }) {
  const presence = () => secretPresence(props.slot);
  const usable = () => snapshot().keyringStatus.available;
  const busy = () => secretBusy() !== null;
  const failure = () => {
    const error = secretError();
    return error?.slot === props.slot ? error.message : null;
  };
  const draft = secretDrafts[props.slot];
  return (
    <View class={`gap-1.5 px-5 py-3 ${props.top === false ? "" : "border-t border-border/60"}`} accessibilityLabel={`secret-form ${props.slot}`}>
      <View class="flex-row items-center justify-between gap-2">
        <Text class="min-w-0 flex-1 text-sm text-foreground">{props.label}</Text>
        <Text class="shrink-0 text-xs" style={{ color: presence() === true ? token("success") : presence() === false ? token("muted-foreground") : token("warning") }} accessibilityLabel={`secret-status ${props.slot}`}>
          {presence() === true ? t("providers.keySaved") : presence() === false ? t("plugins.config.notSet") : t("free.status.unknown")}
        </Text>
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        <Input
          accessibilityLabel={`${props.label} · ${t("settings.apiKey", "setup")}`}
          masked
          autoCorrect={false}
          autoCapitalize="none"
          value={draft()}
          onChange={(e) => draft.set(e.value)}
          onSubmit={() => setSecret(props.slot)}
          placeholder={t("providers.apiKey")}
          class={`h-8 min-w-36 flex-1 border border-border/80 bg-input px-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
        />
        <ActionButton
          small
          primary
          label={secretBusy() === `ada.secret.key.set:${props.slot}` ? t("settings.saving") : t("common.save")}
          accessibilityLabel={`${t("common.save")}: ${props.label}`}
          disabled={busy() || !usable()}
          onPress={() => setSecret(props.slot)}
        />
        <ActionButton
          small
          label={secretBusy() === `ada.secret.key.clear:${props.slot}` ? t("settings.saving") : t("providers.clearKey")}
          accessibilityLabel={`${t("providers.clearKey")}: ${props.label}`}
          disabled={busy() || !usable()}
          onPress={() => clearSecret(props.slot)}
        />
      </View>
      {failure() === null ? null : (
        <ErrorBanner compact label={`secret-error ${props.slot}`} text={failure() ?? ""} />
      )}
    </View>
  );
}

// ---- Builder ----------------------------------------------------------------------------------

const BUILDER_DEFAULTS = { mode: "deep", backend: "auto", rounds: 2, generateAssets: false };
const MODES = ["clean-room", "deep"] as const;
const ROUNDS: [number, number] = [0, 6];

const builder = (): Obj => ({ ...BUILDER_DEFAULTS, ...obj(settings().builderDefaults) });
const patchBuilder = (patch: Obj): void => saveSettings({ builderDefaults: { ...builder(), ...patch } });

const ENGINES: { id: Exclude<EngineId, "local">; label: string; url: string; modelKey: string }[] = [
  { id: "comfyui", label: "ComfyUI", url: "http://127.0.0.1:8188", modelKey: "asModel" },
  { id: "piper", label: "Piper", url: "http://127.0.0.1:5000", modelKey: "asVoice" },
  { id: "whisper", label: "Whisper", url: "http://127.0.0.1:9000", modelKey: "asModel" },
];

const engine = (id: string): Obj => {
  const known = ENGINES.find((e) => e.id === id);
  return { url: known?.url ?? "", model: "", enabled: false, ...obj(obj(settings().mediaEngines)[id]) };
};
const patchEngine = (id: string, patch: Obj): void =>
  saveSettings({ mediaEngines: { ...obj(settings().mediaEngines), [id]: { ...engine(id), ...patch } } });

// ---- Assets: the card's memory and the media-engine probes ------------------------------------
//
// `assets.gpu.status {}` is a read of the card on the shell's own thread; `assets.gpu.release {}`
// asks the local model server and ComfyUI to give it back and answers with a fresh reading of the
// same shape, so the panel updates in one round trip and never runs a second probe.
// `assets.engine.test {engine, url, model}` probes one engine with the value of the form's draft.

/** Below a gigabyte it is a window compositor or a browser, not a model engine (legacy `GpuCard.tsx:20`). */
const HOLDER_FLOOR_MIB = 1024;
/** A read at most this long: past it the card says it has no answer instead of waiting forever. */
const GPU_WINDOW_MS = 20_000;
/** A release is two 5 s requests and a reading; the button frees itself past this. */
const GPU_RELEASE_WINDOW_MS = 20_000;
/** A probe answers within the shell's own 10 s bound; the Test button frees itself past this. */
const ENGINE_WINDOW_MS = 15_000;
const ENGINE_STATES: EngineTestState[] = ["ready", "unreachable", "failed", "not-installed", "not-local", "no-url", "invalid-url"];

interface GpuAdapterReading {
  totalMiB?: number;
  usedMiB?: number;
  freeMiB?: number;
  holders?: GpuHolder[];
  platform?: string;
  name?: string;
  backend?: string;
  unified?: boolean;
  detail?: string;
}

type GpuCardStatus = GpuStatus & { adapters?: GpuAdapterReading[] };

interface GpuCardReading {
  name: string;
  backend: string;
  unified: boolean;
  detail: string;
  total: number | null;
  used: number | null;
  free: number | null;
  holders: GpuHolder[];
}

/** The last reading, `null` until one arrives; `available: false` carries the driver's reason. */
const gpu = signal<GpuCardStatus | null>(null);
const gpuReading = signal(false);
const gpuFreeing = signal(false);
/** What the last release did: `freed` when an engine let go, `nothing` when neither answered. */
const gpuNote = signal<"freed" | "nothing" | null>(null);
const engineTesting = signal<string[]>([]);
const engineTests = signal<Record<string, EngineTest | undefined>>({});

let gpuTimer: ReturnType<typeof setTimeout> | null = null;
let releaseTimer: ReturnType<typeof setTimeout> | null = null;
const engineTimers = new Map<string, ReturnType<typeof setTimeout>>();

const gpuMetadata = (data: Obj): Partial<GpuStatus> => {
  const platformName = str(data.platform).trim() || undefined;
  const name = str(data.name).trim() || undefined;
  const backend = str(data.backend).trim() || undefined;
  const unified = typeof data.unified === "boolean" ? data.unified : undefined;
  const detail = str(data.detail).trim() || undefined;
  return {
    ...(platformName !== undefined ? { platform: platformName } : {}),
    ...(name !== undefined ? { name } : {}),
    ...(backend !== undefined ? { backend } : {}),
    ...(unified !== undefined ? { unified } : {}),
    ...(detail !== undefined ? { detail } : {}),
  };
};

const gpuHolders = (data: Obj): GpuHolder[] =>
  (Array.isArray(data.holders) ? data.holders : [])
    .map((holder) => obj(holder))
    .map((holder) => ({ name: str(holder.name), usedMiB: num(holder.usedMiB) ?? 0 }))
    .filter((holder) => holder.name !== "");

const readGpuAdapter = (value: unknown): GpuAdapterReading | null => {
  const data = obj(value);
  if (data.available === false) return null;
  const extra = gpuMetadata(data);
  const totalMiB = num(data.totalMiB);
  const usedMiB = num(data.usedMiB);
  const freeMiB = num(data.freeMiB);
  const holders = gpuHolders(data);
  const hasData = totalMiB !== undefined || usedMiB !== undefined || freeMiB !== undefined
    || extra.name !== undefined || extra.backend !== undefined || extra.detail !== undefined
    || extra.platform !== undefined || holders.length > 0;
  if (!hasData) return null;
  return {
    ...extra,
    ...(totalMiB !== undefined ? { totalMiB } : {}),
    ...(usedMiB !== undefined ? { usedMiB } : {}),
    ...(freeMiB !== undefined ? { freeMiB } : {}),
    ...(holders.length > 0 ? { holders } : {}),
  };
};

/** The `assets.gpu.status` event. A payload without a boolean `available` is not a reading and is ignored. */
function readGpuStatus(value: unknown): GpuCardStatus | null {
  const data = obj(value);
  const extra = gpuMetadata(data);
  if (data.available === false) return { available: false, error: str(data.error), checkedAt: num(data.checkedAt), ...extra };
  if (data.available !== true) return null;
  const totalMiB = num(data.totalMiB);
  const usedMiB = num(data.usedMiB);
  const freeMiB = num(data.freeMiB);
  const holders = gpuHolders(data);
  const adapters = (Array.isArray(data.adapters) ? data.adapters : [])
    .map((adapter) => readGpuAdapter(adapter))
    .filter((adapter): adapter is GpuAdapterReading => adapter !== null);
  const hasMetadata = extra.name !== undefined || extra.backend !== undefined || extra.detail !== undefined || extra.platform !== undefined;
  if (totalMiB === undefined && usedMiB === undefined && freeMiB === undefined && !hasMetadata && holders.length === 0 && adapters.length === 0) return null;
  return {
    available: true,
    holders,
    checkedAt: num(data.checkedAt),
    ...extra,
    ...(totalMiB !== undefined ? { totalMiB } : {}),
    ...(usedMiB !== undefined ? { usedMiB } : {}),
    ...(freeMiB !== undefined ? { freeMiB } : {}),
    ...(adapters.length > 0 ? { adapters } : {}),
  };
}

function gpuIdle(): void {
  if (gpuTimer !== null) clearTimeout(gpuTimer);
  gpuTimer = null;
  gpuReading.set(false);
}

function releaseIdle(): void {
  if (releaseTimer !== null) clearTimeout(releaseTimer);
  releaseTimer = null;
  gpuFreeing.set(false);
}

/** Asks the shell for one reading; one at a time, and never while a release is in flight. */
export function refreshGpu(): void {
  if (gpuReading() || gpuFreeing()) return;
  gpuReading.set(true);
  try {
    host.post("assets.gpu.status", {});
  } catch {
    gpuIdle();
    return;
  }
  gpuTimer = setTimeout(gpuIdle, GPU_WINDOW_MS);
}

/** Asks the local model server and ComfyUI to give the card back; the answer carries a fresh reading. */
export function releaseGpu(): void {
  if (gpuFreeing() || gpuReading()) return;
  gpuFreeing.set(true);
  gpuNote.set(null);
  try {
    host.post("assets.gpu.release", {});
  } catch {
    releaseIdle();
    return;
  }
  releaseTimer = setTimeout(releaseIdle, GPU_RELEASE_WINDOW_MS);
}

/** Probes one engine with the draft on screen, not the saved setting. */
export function testEngine(engineId: string, url: string, model: string): void {
  if (engineTesting().includes(engineId)) return;
  engineTesting.set([...engineTesting(), engineId]);
  try {
    host.post("assets.engine.test", { engine: engineId, url, model });
  } catch {
    engineIdle(engineId);
    return;
  }
  engineTimers.set(engineId, setTimeout(() => engineIdle(engineId), ENGINE_WINDOW_MS));
}

function engineIdle(engineId: string): void {
  const timer = engineTimers.get(engineId);
  if (timer !== undefined) clearTimeout(timer);
  engineTimers.delete(engineId);
  if (engineTesting().includes(engineId)) engineTesting.set(engineTesting().filter((other) => other !== engineId));
}

/** The `assets.engine.test` event; a status this page does not know is not drawn. */
function readEngineTest(value: unknown): EngineTest | null {
  const data = obj(value);
  const id = str(data.engine);
  const status = str(data.status) as EngineTestState;
  if (id === "" || !ENGINE_STATES.includes(status)) return null;
  const choices = Array.isArray(data.choices) ? data.choices.filter((choice): choice is string => typeof choice === "string") : [];
  return {
    engine: id,
    ok: data.ok === true,
    status,
    version: typeof data.version === "string" ? data.version : null,
    error: typeof data.error === "string" ? data.error : null,
    url: str(data.url),
    choices,
    latencyMs: num(data.latencyMs),
    binary: typeof data.binary === "string" ? data.binary : null,
    model: typeof data.model === "string" ? data.model : null,
    modelFile: typeof data.modelFile === "boolean" ? data.modelFile : null,
    checkedAt: num(data.checkedAt),
  };
}

function applyGpuStatus(value: unknown): void {
  const status = readGpuStatus(value);
  if (status === null) return;
  gpu.set(status);
  gpuIdle();
}

/** The release answer: what let go, and the reading that came with it (never a second probe). */
function applyGpuRelease(value: unknown): void {
  const answer = obj(value);
  if (typeof answer.released !== "boolean") return;
  gpuNote.set(answer.released ? "freed" : "nothing");
  const status = readGpuStatus(answer.status);
  if (status !== null) gpu.set(status);
  releaseIdle();
}

function applyEngineTest(value: unknown): void {
  const test = readEngineTest(value);
  if (test === null) return;
  engineTests.set({ ...engineTests(), [test.engine]: test });
  engineIdle(test.engine);
}

let assetsEnginesChecked = false;

/** Probes local media engines once per session when Assets opens, using their saved config. */
export function checkAssetsEnginesOnOpen(): void {
  if (assetsEnginesChecked) return;
  assetsEnginesChecked = true;
  for (const item of ENGINES) {
    if (engineTests()[item.id] !== undefined || engineTesting().includes(item.id)) continue;
    const stored = engine(item.id);
    testEngine(item.id, str(stored.url), str(stored.model));
  }
}

/** Wires the three probe events. Called once, from the root. */
export function connectAssetsProbes(): void {
  host.on<unknown>("assets.gpu.status", applyGpuStatus);
  host.on<unknown>("assets.gpu.release", applyGpuRelease);
  host.on<unknown>("assets.engine.test", applyEngineTest);
}

// The card is read when it is shown, as the legacy card reads on mount; `untracked` keeps the
// probe's own signals out of this effect's dependencies.
effect(() => {
  const shown = screen() === "settings" && settingsSection() === "assets";
  if (shown) untracked(refreshGpu);
});

/** `1536` MiB as the card writes a size: one decimal, in GB (legacy `GpuCard.tsx:22-24`). */
const gb = (mib: number): string => `${(mib / 1024).toFixed(1)} GB`;

/** The last path segment of a holder's command line: the executable's name, not its arguments. */
const holderName = (name: string): string => name.split(/[\\/]/).pop() || name;

// Tooling helpers and state shared by Builder's engine rows/REA card and the Integrations REA card.
const builderTool = (id: string): ToolingTool | undefined => toolingTools().find((tool) => tool.id === id);
const toolBusy = (id: string): boolean => toolingActionBusy()[id] === true;
const toolLocked = (id: string): boolean => toolBusy(id) || toolingRecommendedBusy();
const toolError = (id: string): string | undefined => toolingActionError()[id] ?? undefined;
const toolDetail = (id: string): string | undefined => toolingActionDetail()[id] ?? undefined;
const toolAdmin = (id: string): { command: string; detail?: string } | undefined => toolingAdmin()[id];
const toolReady = (tool?: ToolingTool): boolean => tool?.installed === true && tool?.verified === true;
const toolVersion = (tool?: ToolingTool): string => (tool !== undefined && typeof tool.version === "string" ? tool.version.trim() : "");
const toolLatest = (tool?: ToolingTool): string => (tool !== undefined && typeof tool.latest === "string" ? tool.latest.trim() : "");

// REA is one state shared by Builder and Integrations: when tooling status has the REA row,
// `installed && verified` is the single source of readiness; without it detection and the
// integration check decide. A ready source hides stale non-ok check details.
const reaIntegration = () => integrationStatus("rea");
const reaTool = (): ToolingTool | undefined => builderTool("rea");
const reaDetection = () => detection()?.rea ?? null;
const reaReady = (): boolean => {
  const tool = reaTool();
  if (tool !== undefined) return toolReady(tool);
  return reaReadyFrom(reaDetection()?.state === "ok", false, reaIntegration()?.state === "ok");
};
const reaAction = (): "install" | "reinstall" | null => {
  const tool = reaTool();
  if (tool !== undefined) return toolReady(tool) ? null : tool.installed === true ? "reinstall" : "install";
  return reaReady() ? null : "install";
};
const reaVersion = (): string => reaDetection()?.version || reaIntegration()?.version || toolVersion(reaTool()) || "";
const reaLatest = (): string => toolLatest(reaTool());
const reaShownVersion = (): string => {
  const installed = reaVersion();
  if (installed !== "") return installed;
  const latest = reaLatest();
  return latest !== "" ? latest : t("runtime.noValue");
};
const reaStateText = (): string => {
  if (reaReady()) return t("common.ready");
  if (reaTool()?.installed === true) return t("common.notReady");
  if (reaDetection()?.state === "unavailable" || reaTool() !== undefined) return t("builder.settings.unavailable");
  return t("free.status.unknown");
};
const reaStateTone = () => {
  if (reaReady()) return "ok" as const;
  if (reaDetection()?.state === "unavailable" || reaTool() !== undefined) return "warn" as const;
  return "neutral" as const;
};
const reaEffectiveCheckState = (): CheckState => {
  const checked = checkState("rea");
  return reaTool() !== undefined && checked === "ok" && !reaReady() ? "missing" : checked;
};
const reaCheckState = (): CheckState | "checking" => {
  if (isChecking("rea")) return "checking";
  if (reaReady()) return "ok";
  return reaEffectiveCheckState();
};
const reaDetail = (): string => {
  const status = reaIntegration();
  const integrationState = reaEffectiveCheckState();
  const raw = status?.detail ?? "";
  const fromCheck = raw === "" ? "" : stripSettingsHint(integrationState, raw).trim();
  const detail = reaDetailFrom(fromCheck, integrationState, reaReady());
  if (detail !== "") return detail;
  if (reaReady()) return "";
  const error = reaDetection()?.error;
  return typeof error === "string" ? error.trim() : "";
};
const reaDetailShown = (): boolean => reaDetail() !== "" && reaCheckState() !== "failed";

function renderToolingState(id: string, tool?: ToolingTool) {
  const prereqs = () => tool?.prerequisites ?? [];
  const progress = () => toolingProgress()[id];
  return (
    <>
      {tool?.detail ? <Text class="text-xs text-muted-foreground" accessibilityLabel={`builder-tool-detail ${id}`}>{tool.detail}</Text> : null}
      {prereqs().length > 0 ? (
        <View class="min-w-0 gap-1" accessibilityLabel={`builder-prerequisites ${id}`}>
          {prereqs().map((req) => (
            <View class="min-w-0 flex-row flex-wrap items-center gap-1.5" accessibilityLabel={`builder-prerequisite ${id} ${req.id}`}>
              <Badge text={req.found ? t("common.ready") : t("setup.needsYou")} tone={req.found ? "ok" : "warn"} />
              <Text class="shrink-0 text-xs font-medium text-foreground">{req.name}</Text>
              {req.path ? (
                <Tip tip={fullTip(req.path)} class="min-w-0">
                  <Text class="line-clamp-1 min-w-0 font-mono text-xs text-muted-foreground">{req.path}</Text>
                </Tip>
              ) : null}
            </View>
          ))}
        </View>
      ) : null}
      {toolBusy(id) ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel={`builder-tooling-busy ${id}`}>{t("integrations.local.working")}</Text>
      ) : null}
      {progress() ? (
        <View class="min-w-0 gap-1" accessibilityLabel={`builder-tooling-progress ${id}`}>
          <Badge
            label={`builder-tooling-progress-phase ${id}`}
            text={toolingPhaseLabel(progress()!.phase)}
            tone="info"
          />
          <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{progress()!.detail}</Text>
        </View>
      ) : null}
      {toolError(id) ? <ErrorBanner compact label={`builder-tooling-error ${id}`} text={toolError(id)!} /> : null}
      {toolDetail(id) && toolDetail(id) !== tool?.detail && !toolError(id) ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel={`builder-tooling-detail ${id}`}>{toolDetail(id)!}</Text>
      ) : null}
      {toolAdmin(id) ? (
        <View class="min-w-0 gap-1.5 border-t border-border/50 pt-2" accessibilityLabel={`builder-tooling-admin ${id}`}>
          <Text class="text-xs font-medium text-warning">{t("chat.elevationTitle")}</Text>
          <Text class="text-xs text-muted-foreground">{t("chat.permissionReason.elevated")}</Text>
          <Tip tip={fullTip(toolAdmin(id)!.command)} class="min-w-0">
            <Text class="line-clamp-1 min-w-0 font-mono text-xs text-foreground">{toolAdmin(id)!.command}</Text>
          </Tip>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <ActionButton
              small
              primary
              icon="Download"
              label={t("settings.malwareLab.step.install")}
              accessibilityLabel={`builder-tooling-confirm ${id}`}
              disabled={toolBusy(id)}
              onPress={() => confirmToolingAdmin(id)}
            />
            <ActionButton
              small
              label={t("common.cancel")}
              accessibilityLabel={`builder-tooling-cancel ${id}`}
              onPress={() => cancelToolingAdmin(id)}
            />
          </View>
        </View>
      ) : null}
    </>
  );
}

export function Builder() {
  const track = scopedTrack();
  const unavailableAgentsOpen = signal(false);
  effect(() => {
    untracked(() => {
      if (!toolingStatusLoaded() && !toolingStatusBusy()) fetchToolingStatus();
    });
  });
  const defaults = () => builder();
  const backend = () => snapshot().builder?.backend;
  const backendState = () => builderBackendState(backend());
  const backendStateText = (): string => {
    const state = backendState();
    if (state === "ready") return t("common.ready");
    if (state === "missing") return t("builder.settings.unavailable");
    if (state === "failed") return t("builder.failed");
    return t("settings.checking");
  };
  const backendStateTone = (): "ok" | "bad" | "warn" | "neutral" => {
    const state = backendState();
    if (state === "ready") return "ok";
    if (state === "failed") return "bad";
    if (state === "missing") return "warn";
    return "neutral";
  };
  const backendError = (): string => {
    const current = backend();
    if (current === null || current === undefined || current.state === "ready") return "";
    return builderBackendError(current) || t("builder.backendMissing");
  };
  const rows = () => builderBackendRows(backend(), detection()?.agents);
  const allAgents = (): (BuilderBackendRow & { path?: string | null })[] => {
    const backendRows = rows();
    const detectionRows = detection()?.agents ?? [];
    const detectionById = new Map(detectionRows.map((agent) => [agent.id, agent]));
    const seen = new Set<string>();
    const merged: (BuilderBackendRow & { path?: string | null })[] = [];
    for (const row of backendRows) {
      if (row.id === "" || seen.has(row.id)) continue;
      seen.add(row.id);
      merged.push({ ...row, path: detectionById.get(row.id)?.path ?? null });
    }
    for (const agent of detectionRows) {
      if (agent.id === "" || seen.has(agent.id)) continue;
      seen.add(agent.id);
      merged.push({
        id: agent.id,
        name: agent.name || agent.id,
        kind: agent.kind === "api" ? "api" : "agent",
        needsKey: agent.needsKey === true,
        reason: typeof agent.reason === "string" && agent.reason.trim() !== "" ? agent.reason : undefined,
        available: agent.detected === true && agent.needsKey !== true,
        path: agent.path,
      });
    }
    return merged;
  };
  const availableAgents = () => allAgents().filter((row) => row.available);
  const unavailableAgents = () => allAgents().filter((row) => !row.available);
  const selectedBackend = () => builderBackendPicked() ?? str(defaults().backend, "auto");
  const isSelected = (id: string): boolean => {
    const selected = selectedBackend();
    if (selected === id) return true;
    if (selected === "auto") return false;
    const row = findBuilderBackendRow(rows(), selected);
    return row !== undefined && (row.id === id || builderBackendMatches(row, id));
  };
  const recheckBuilder = (): void => {
    refreshBuilderBackend();
    refreshToolingDetection();
    fetchToolingStatus();
  };
  const BUILDER_ENGINE_IDS = ["unity", "unreal", "godot", "rust"];
  const builderEngineRows = () => {
    const detected = detection()?.engines ?? [];
    const ids: string[] = [];
    for (const id of BUILDER_ENGINE_IDS) {
      if (detected.some((row) => row.id === id) || builderTool(id) !== undefined) ids.push(id);
    }
    for (const row of detected) if (!ids.includes(row.id)) ids.push(row.id);
    return ids.map((id) => ({ id, engine: detected.find((row) => row.id === id), tool: builderTool(id) }));
  };
  const renderEngineRow = (id: string, engine?: DetectionEngine, tool?: ToolingTool) => {
    const name = engine?.name || tool?.title || id;
    const details = [engine?.program, engine?.needs].filter((value): value is string => typeof value === "string" && value.trim() !== "").join(" · ");
    const action = (): "ready" | "reinstall" | "install" => {
      if (tool !== undefined) return toolReady(tool) ? "ready" : tool.installed === true ? "reinstall" : "install";
      return engine?.ready === true ? "ready" : "install";
    };
    const ready = () => action() === "ready";
    const shownVersion = () => {
      const detected = typeof engine?.version === "string" ? engine.version.trim() : "";
      const installed = detected !== "" ? detected : toolVersion(tool);
      if (installed !== "") return installed;
      const latest = toolLatest(tool);
      return latest !== "" ? latest : t("runtime.noValue");
    };
    return (
      <View class={`min-w-0 gap-2 bg-background/40 px-3 py-2 ${round("control")}`} accessibilityLabel={`settings-engine ${id}`} ref={track(`builder:engine:${id}`)}>
        <View class="min-w-0 flex-row items-start justify-between gap-3">
          <Tip tip={details === "" ? undefined : fullTip(details)} class="min-w-0 flex-1">
            <View class="w-full min-w-0 flex-1 gap-0.5">
              <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                <Text class="min-w-0 truncate text-sm text-foreground">{name}</Text>
                <Badge text={ready() ? t("common.ready") : t("common.notReady")} tone={ready() ? "ok" : "warn"} />
              </View>
              {engine?.needs ? <Text class="line-clamp-1 min-w-0 text-xs text-muted-foreground">{engine.needs}</Text> : null}
            </View>
          </Tip>
          <View class="shrink-0 flex-row flex-wrap items-center justify-end gap-2">
            <Text class="shrink-0 font-mono text-xs text-muted-foreground" accessibilityLabel={`engine-version ${id}`} ref={track(`builder:engine:${id}:version`)}>{shownVersion()}</Text>
            {action() !== "ready" ? (
              <ActionButton
                small
                icon={action() === "reinstall" ? "Wrench" : "Download"}
                label={action() === "reinstall" ? t("tooling.reinstall") : t("settings.malwareLab.step.install")}
                accessibilityLabel={action() === "reinstall" ? `engine-reinstall ${id}` : `engine-install ${id}`}
                disabled={!tool || !tool.installable || toolLocked(id)}
                hint={!tool || !tool.installable ? t("tooling.notInstallable") : undefined}
                onPress={() => installTooling(id)}
              />
            ) : null}
            {tool !== undefined ? (
              <ActionButton
                small
                icon="ShieldCheck"
                label={t("runtime.checkLabel")}
                accessibilityLabel={`engine-verify ${id}`}
                disabled={toolLocked(id) || !toolingStatusLoaded()}
                onPress={() => verifyTooling(id)}
              />
            ) : null}
          </View>
        </View>
        {tool !== undefined ? renderToolingState(id, tool) : null}
      </View>
    );
  };
  const renderToolchainRow = (row: DetectionToolchain) => {
    const details = [row.path, row.neededFor].filter((value): value is string => typeof value === "string" && value.trim() !== "").join(" · ");
    return (
      <Tip tip={details === "" ? undefined : fullTip(details)} class="w-full min-w-0">
        <View class={`w-full min-w-0 flex-row flex-wrap items-center justify-between gap-2 bg-background/40 px-3 py-2 ${round("control")}`} accessibilityLabel={`settings-toolchain ${row.id}`} ref={track(`builder:toolchain:${row.id}`)}>
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row flex-wrap items-center gap-2">
              <Text class="min-w-0 truncate text-sm text-foreground" ref={track(`builder:toolchain:${row.id}:name`)}>{row.name}</Text>
              <Badge text={row.found ? t("builder.settings.agentReady") : t("builder.settings.unavailable")} tone={row.found ? "ok" : "warn"} />
            </View>
            {row.neededFor ? <Text class="line-clamp-1 min-w-0 text-xs text-muted-foreground">{row.neededFor}</Text> : null}
          </View>
          <Text class="shrink-0 font-mono text-xs text-muted-foreground" accessibilityLabel={`toolchain-version ${row.id}`} ref={track(`builder:toolchain:${row.id}:version`)}>{row.version || t("runtime.noValue")}</Text>
        </View>
      </Tip>
    );
  };
  const use = (id: string, disabled = false) => (
    <Button accessibilityLabel={`builderDefaults.backend ${id}`} selected={isSelected(id)} disabled={disabled || (id !== "auto" && builderBackendRefreshing())}
      onPress={() => configureBuilderBackend(id)} class={`h-8 min-w-16 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent selected:bg-primary/10 ${FOCUS} ${DISABLED} ${round("control")}`}>
      <Text class="text-xs font-medium text-primary">{isSelected(id) ? "✓" : t("builder.settings.use")}</Text>
    </Button>
  );
  const renderAgentRow = (row: BuilderBackendRow & { path?: string | null }) => {
    const kindText = row.kind === "api" ? t("builder.settings.agentApi") : t("builder.settings.agentCli");
    const statusLine = row.available
      ? [t("builder.settings.agentReady"), row.model].filter(Boolean).join(" · ")
      : row.reason || t("common.notReady");
    const details = [row.path, row.reason].filter((value): value is string => typeof value === "string" && value.trim() !== "").join(" · ");
    return (
      <View class={`min-w-0 w-full flex-row flex-wrap items-center justify-between gap-2 bg-background/40 px-3 py-2 ${round("control")}`} accessibilityLabel={`builder-agent ${row.id}`} ref={track(`builder:agent:${row.id}`)}>
        <Tip tip={details === "" ? undefined : fullTip(details)} class="min-w-0 flex-1">
          <View class="w-full min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row flex-wrap items-center gap-2">
              <Text class="min-w-0 truncate text-sm text-foreground" ref={track(`builder:agent:${row.id}:name`)}>{row.name}</Text>
              <Text class={`shrink-0 border border-border/80 px-2 py-0.5 text-xs text-muted-foreground ${round("chip")}`}>{kindText}</Text>
              <Badge text={row.available ? t("builder.settings.agentReady") : t("builder.settings.unavailable")} tone={row.available ? "ok" : "warn"} />
              {row.needsKey ? <Badge text={t("settings.apiKey")} tone="warn" /> : null}
            </View>
            {statusLine ? <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{statusLine}</Text> : null}
            {row.path ? <Text class="line-clamp-1 min-w-0 font-mono text-xs text-muted-foreground" ref={track(`builder:agent:${row.id}:path`)}>{row.path}</Text> : null}
          </View>
        </Tip>
        <View class="shrink-0">{use(row.id, !row.available)}</View>
      </View>
    );
  };
  return (
    <View class="gap-5" accessibilityLabel="section-builder">
      <SectionCard
        title={t("settings.tab.builder")}
        icon="hammer"
        action={
          <View class="flex-row items-center gap-2">
            <Badge text={backendStateText()} tone={backendStateTone()} />
            <Button accessibilityLabel="builder-refresh" onPress={recheckBuilder} disabled={builderBackendRefreshing()} class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}>
              <Text class="text-xs font-medium text-primary">{t("builder.settings.recheck")}</Text>
            </Button>
          </View>
        }
      >
        {backendError() ? <View class="px-4 py-3"><TonePanel tone={backendState() === "failed" ? "destructive" : "warning"} icon="TriangleAlert" label="builder-error"><Text class="text-sm text-foreground">{backendError()}</Text></TonePanel></View> : null}
        <View class="flex-row flex-wrap items-center gap-2 px-4 py-3" accessibilityLabel="builder-summary">
          <View class={`min-w-28 max-w-full flex-1 gap-0.5 bg-background/40 px-3 py-2 ${round("control")}`}>
            <Text class="text-xs text-muted-foreground">{t("builder.backend")}</Text>
            <Text class="line-clamp-1 font-mono text-sm font-medium text-foreground">{backend()?.name || t("builder.settings.agentAuto")}</Text>
          </View>
          <View class={`min-w-28 max-w-full flex-1 gap-0.5 bg-background/40 px-3 py-2 ${round("control")}`}>
            <Text class="text-xs text-muted-foreground">{t("builder.status")}</Text>
            <Text class="font-mono text-sm font-medium text-foreground">{backendStateText()}</Text>
          </View>
          <View class={`min-w-28 max-w-full flex-1 gap-0.5 bg-background/40 px-3 py-2 ${round("control")}`}>
            <Text class="text-xs text-muted-foreground">{t("builder.settings.agents")}</Text>
            <Text class="font-mono text-sm font-medium text-foreground">{fmt(t("builder.settings.available"), { count: availableAgents().length, total: allAgents().length })}</Text>
          </View>
        </View>
      </SectionCard>
      <SectionCard title={t("builder.settings.platform")} icon="cpu">
        {detection() === null || detection() === undefined ? (
          <View class="px-4 py-3" accessibilityLabel="settings-detection-state">
            <Text class="text-xs text-muted-foreground">{detection() === null ? t("settings.checking") : t("builder.settings.unavailable")}</Text>
          </View>
        ) : null}
        {toolingStatusError() ? (
          <View class="px-4 pt-3">
            <ErrorBanner compact label="builder-tooling-status-error" text={toolingStatusError()!} />
          </View>
        ) : null}
        {(detection() !== null && detection() !== undefined) || builderEngineRows().length > 0 ? (
          <View accessibilityLabel="settings-detection">
            <View class="gap-2 border-t border-border/60 px-4 py-3" accessibilityLabel="settings-detection-engines" ref={track("builder:engines-section")}>
              <View class="flex-row items-center gap-2"><Glyph name="Cpu" size={GLYPH_SIZE.badge} tone="neutral" /><Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("settings.integrationsEngines")}</Text></View>
              {builderEngineRows().length === 0 ? <Text class="text-xs text-muted-foreground">{t("common.none")}</Text> : <View class="gap-1.5">{builderEngineRows().map(({ id, engine, tool }) => renderEngineRow(id, engine, tool))}</View>}
            </View>
            {detection() !== null && detection() !== undefined ? (
              <View class="gap-2 border-t border-border/60 px-4 py-3" accessibilityLabel="settings-detection-toolchains" ref={track("builder:toolchains-section")}>
                <View class="flex-row items-center gap-2"><Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" /><Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("builder.settings.tools")}</Text></View>
                {detection()!.toolchains.length === 0 ? <Text class="text-xs text-muted-foreground">{t("common.none")}</Text> : <View class="gap-1.5">{detection()!.toolchains.map((row) => renderToolchainRow(row))}</View>}
              </View>
            ) : null}
          </View>
        ) : null}
        <View class="gap-2 border-t border-border/60 px-4 py-3" accessibilityLabel="settings-detection-agents" ref={track("builder:agents-section")}>
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Glyph name="Bot" size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("builder.settings.agents")}</Text>
            </View>
            <Text class="text-xs text-muted-foreground" accessibilityLabel="builder-agents-count">{fmt(t("builder.settings.available"), { count: availableAgents().length, total: allAgents().length })}</Text>
          </View>
          <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2" accessibilityLabel="builder-auto-agent">
            <Text class="text-xs font-medium text-foreground">{t("builder.settings.agentAuto")}</Text>
            <View class="shrink-0 flex-row items-center gap-2">{use("auto")}</View>
          </View>
          {allAgents().length === 0 ? <Text class="text-xs text-muted-foreground">{t("common.none")}</Text> : null}
          {availableAgents().length > 0 ? (
            <View class="min-w-0 gap-1.5">{availableAgents().map(renderAgentRow)}</View>
          ) : null}
          {unavailableAgents().length > 0 ? (
            <Collapsible
              open={unavailableAgentsOpen()}
              reveal
              class="border-t border-border/60"
              content={<View class="min-w-0 gap-1.5 py-2" accessibilityLabel="builder-unavailable-agents">{unavailableAgents().map(renderAgentRow)}</View>}
            >
              <Button
                accessibilityLabel="builder-unavailable-agents-toggle"
                selected={unavailableAgentsOpen()}
                onPress={() => unavailableAgentsOpen.set(!unavailableAgentsOpen())}
                class={`w-full flex-row items-center justify-between gap-2 py-2 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
              >
                <View class="flex-row items-center gap-2">
                  <Glyph name={unavailableAgentsOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
                  <Text class="text-xs font-medium text-foreground">{t("builder.settings.unavailable")}</Text>
                </View>
                <Text class="font-mono text-xs text-muted-foreground">{String(unavailableAgents().length)}</Text>
              </Button>
            </Collapsible>
          ) : null}
        </View>
      </SectionCard>
      <SectionCard
        title={t("settings.integrationsRea")}
        icon="Network"
        info={t("settings.help.rea")}
        action={<Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="rea-version">{reaShownVersion()}</Text>}
      >
        <View class="gap-2.5 px-4 py-3" accessibilityLabel="builder-rea-engine">
          <CheckRow id="rea" name="REA" />
          {reaDetailShown() ? <Text class="text-xs text-muted-foreground" accessibilityLabel="rea-detail">{reaDetail()}</Text> : null}
          <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel="builder-rea-actions">
            {reaAction() !== null ? (
              <ActionButton
                small
                icon={reaAction() === "reinstall" ? "Wrench" : "Download"}
                label={reaAction() === "reinstall" ? t("tooling.reinstall") : t("settings.malwareLab.step.install")}
                accessibilityLabel={reaAction() === "reinstall" ? "rea-reinstall" : "rea-install"}
                disabled={!reaTool() || !reaTool()!.installable || toolLocked("rea")}
                hint={!reaTool() || !reaTool()!.installable ? t("tooling.notInstallable") : undefined}
                onPress={() => installTooling("rea")}
              />
            ) : null}
            {reaTool() !== undefined ? (
              <ActionButton
                small
                icon="ShieldCheck"
                label={t("runtime.checkLabel")}
                accessibilityLabel="rea-verify"
                disabled={toolLocked("rea") || !toolingStatusLoaded()}
                onPress={() => verifyTooling("rea")}
              />
            ) : null}
            <ActionButton
              small
              icon="ArrowRight"
              label={t("settings.tab.integrations")}
              accessibilityLabel="builder-open-integrations"
              onPress={() => settingsSection.set("integrations")}
            />
          </View>
          {reaVersion() ? <Fact label={t("settings.version")} value={reaVersion()} mono /> : null}
          {reaLatest() ? <Fact label={t("settings.updateLatest")} value={reaLatest()} mono /> : null}
          {reaTool() !== undefined ? renderToolingState("rea", reaTool()) : null}
          {detection() === null ? <Text class="text-xs text-muted-foreground">{t("settings.checking")}</Text> : detection() === undefined ? <Text class="text-xs text-muted-foreground">{t("builder.settings.unavailable")}</Text> : reaDetection() ? (
            <View class="gap-2 border-t border-border/60 pt-2.5" accessibilityLabel="settings-detection-rea">
              <View class="flex-row flex-wrap items-center gap-2">
                <Badge text={reaStateText()} tone={reaStateTone()} />
                <Text class="text-xs text-muted-foreground">{t("settings.state")}</Text>
              </View>
              {reaDetection()!.directory ? <Fact label={t("work.folder")} value={reaDetection()!.directory!} mono /> : null}
              {reaDetection()!.node ? <Fact label="Node" value={reaDetection()!.node!} mono /> : null}
              {!reaReady() && reaDetection()!.error ? <Fact label={t("tui.section.error")} value={reaDetection()!.error!} /> : null}
            </View>
          ) : null}
        </View>
      </SectionCard>
      <ScultaCard />
      <SectionCard title={t("builder.settings.defaults")} icon="hammer" info={t("builder.settings.defaultsInfo")}>
        <Row label={t("builder.settings.mode")} help={t("builder.settings.modeHint")}>
          <SegmentedChoice
            field="builderDefaults.mode"
            value={str(defaults().mode)}
            options={MODES.map((value) => ({ value, label: t(value === "deep" ? "builder.deep" : "builder.cleanRoom") }))}
            onChange={(mode) => patchBuilder({ mode })}
          />
        </Row>
        <Row label={t("builder.settings.rounds")} help={t("builder.roundsHint")}>
          <InlineSlider
            accessibilityLabel="builderDefaults.rounds"
            min={0}
            max={6}
            step={1}
            value={Number(defaults().rounds ?? 2)}
            onChange={(n) => patchBuilder({ rounds: n })}
          />
        </Row>
      </SectionCard>
    </View>
  );
}

// ---- Integrations -----------------------------------------------------------------------------

const KNOWN: Record<string, Obj> = {
  "ida-pro": { enabled: false, config: { userDir: "" }, tools: {} },
  research: { enabled: true, config: { searxngUrl: "" }, tools: {} },
};

const RESEARCH_TOOLS = ["web_search", "read_url", "resolve_library", "query_docs", "search_code"] as const;
const IDA_PRO_TOOLS = [
  "status", "int_convert", "server_health", "list_funcs", "func_query", "lookup_funcs",
  "list_globals", "entity_query", "imports", "imports_query", "find_regex", "decompile",
  "disasm", "func_profile", "analyze_batch", "xrefs_to", "xref_query", "xrefs_to_field",
  "callees", "callgraph", "basic_blocks", "export_funcs", "analyze_function", "analyze_component",
  "trace_data_flow", "find_bytes", "find", "insn_query", "type_query", "read_struct",
  "stack_frame", "get_bytes", "get_int", "get_string", "get_global_value",
] as const;

const integration = (id: string): Obj => {
  const stored = obj(obj(settings().integrations)[id]);
  return { ...KNOWN[id], ...stored, config: { ...obj(KNOWN[id].config), ...obj(stored.config) }, tools: { ...obj(KNOWN[id].tools), ...obj(stored.tools) } };
};

const toolEnabled = (id: string, name: string): boolean => {
  const raw = obj(integration(id).tools)[name];
  if (typeof raw === "boolean") return raw;
  if (raw !== null && typeof raw === "object" && !Array.isArray(raw)) {
    const choice = raw as Obj;
    return choice.specialist !== false || choice.orchestrator === true;
  }
  return true;
};

/** Posts every integration as stored plus the one edit; unknown keys ride along untouched. */
const patchIntegration = (id: string, patch: { enabled?: boolean; config?: Obj; tools?: Obj }): void => {
  const entry = integration(id);
  saveSettings({
    integrations: {
      ...obj(settings().integrations),
      [id]: {
        ...obj(obj(settings().integrations)[id]),
        ...entry,
        ...(patch.enabled === undefined ? {} : { enabled: patch.enabled }),
        config: { ...obj(entry.config), ...patch.config },
        tools: { ...obj(entry.tools), ...patch.tools },
      },
    },
  });
};

const jevProviders = (): string[] => {
  const listed = snapshot().workspaceChoices?.jevProviders ?? [];
  const ids = [...listed];
  if (!ids.includes("auto")) ids.unshift("auto");
  // FreeLLMAPI (and any other built-in Jev preset) follows the provider catalog even when an old
  // shell omits it from workspaceChoices; the provider list itself comes from the snapshot.
  for (const id of ["commandcode", "freellmapi", "openrouter"]) {
    if (snapshot().providers.some((p) => p.id === id) && !ids.includes(id)) ids.push(id);
  }
  return ids;
};
/** Jev is on and the keyring says every candidate provider has no key (unknown is not missing). */
const jevWithoutKey = (): boolean => {
  const ids = jevProviders().filter((id) => id !== "auto");
  const candidates = snapshot().providers.filter((p) => ids.includes(p.id));
  return settingBool("jevEnabled") && candidates.length > 0 && candidates.every((p) => p.hasKey === false);
};

// ---- Integration checks -----------------------------------------------------------------------

type CheckState = IntegrationStatus["state"] | "unchecked";
const CHECK_TEXT: Record<CheckState, string> = { ok: "ckOk", failed: "ckFailed", missing: "ckMissing", unavailable: "ckUnavailable", unchecked: "settings.updateNotChecked" };
/** An id the shell has not answered for is `unchecked`, never `ok` or `missing`; the check reports the state. */
const checkState = (id: string): CheckState => {
  const state = integrationStatus(id)?.state;
  return state !== undefined && CHECK_TEXT[state] !== undefined ? state : "unchecked";
};
const isChecking = (id: string): boolean => integrationChecking().includes(id);

/** The state of one integration as a pill; it reads "Checking…" while its probe runs. */
function CheckBadge(props: { id: string }) {
  const state = () => (props.id === "rea" ? reaCheckState() : isChecking(props.id) ? "checking" : checkState(props.id));
  const labelState = (): CheckState => {
    const current = state();
    return current === "checking" ? "unchecked" : current;
  };
  const quiet = () => state() === "unavailable" || state() === "unchecked" || state() === "checking";
  const color = () => (state() === "ok" ? token("success") : state() === "missing" ? token("warning") : undefined);
  const border = () => (state() === "failed" ? "border-destructive" : quiet() ? "border-border" : "");
  const text = () => (state() === "failed" ? "text-destructive" : quiet() ? "text-muted-foreground" : "");
  return (
    <View class={`rounded-full border px-2 py-0.5 ${border()}`} style={color() === undefined ? undefined : { borderColor: color() }} accessibilityLabel={`integration-state ${props.id} ${state()}`}>
      <Text class={`text-xs ${text()}`} style={color() === undefined ? undefined : { color: color() }}>
        {state() === "checking" ? t("settings.checking", "integrationCheck") : t(CHECK_TEXT[labelState()])}
      </Text>
    </View>
  );
}

const stripSettingsHint = (state: CheckState, text: string): string =>
  state === "missing"
    ? text.replace(/(?:; add it in | in )Settings\s*(?:→|->)\s*Integrations\b| \(Settings\s*(?:→|->)\s*Integrations[^)]*\)/i, "").trim()
    : text;

const CHECK_TONE: Record<CheckState, "ok" | "bad" | "warn" | "neutral"> = {
  ok: "ok",
  failed: "bad",
  missing: "warn",
  unavailable: "neutral",
  unchecked: "neutral",
};

/** Checks list with actionable fix buttons, integration actions and last action outcome. */
function IntegrationExtras(props: { id: string; skipDetail?: string }) {
  const status = () => integrationStatus(props.id);
  const checks = () => (status()?.checks ?? []).filter((c) => c.state !== "ok" || Boolean(c.fix && c.fix.action !== "recheck"));
  // Avoid repeating a standalone "recheck" button directly below CheckRow's own Test button.
  const actions = () => (status()?.actions ?? []).filter((act) => act.id !== "recheck");
  const busy = () => integrationActionBusy()[props.id] ?? null;
  const result = () => integrationActionResult()[props.id];
  return (
    <>
      {checks().length === 0 && actions().length === 0 && result() === undefined ? null : (
        <View class="gap-2 px-4 pb-3" accessibilityLabel={`integration-extras ${props.id}`}>
          {checks().length === 0 ? null : (
            <View class="gap-1.5" accessibilityLabel={`integration-checks-list ${props.id}`}>
              {checks().map((check) => {
                const detail = () => stripSettingsHint(check.state, check.detail ?? "");
                const showDetail = () => detail() !== "" && detail() !== props.skipDetail;
                const fix = () => (check.fix && check.fix.action !== "recheck" ? check.fix : undefined);
                return (
                  <View
                    class={`flex-row flex-wrap items-center justify-between gap-2 bg-background/40 px-2.5 py-1.5 ${round("control")}`}
                    accessibilityLabel={`integration-check-item ${props.id} ${check.id}`}
                  >
                    <View class="min-w-0 flex-1 gap-0.5">
                      <View class="flex-row flex-wrap items-center gap-1.5">
                        <Badge tone={CHECK_TONE[check.state] ?? "neutral"} text={t(CHECK_TEXT[check.state] ?? "settings.updateNotChecked")} />
                        <Text class="text-xs font-medium text-foreground">{check.label}</Text>
                      </View>
                      {showDetail() ? (
                        <Text class="text-xs text-muted-foreground">{detail()}</Text>
                      ) : null}
                    </View>
                    {fix() ? (
                      <ActionButton
                        small
                        icon="Wrench"
                        label={fix()!.label}
                        accessibilityLabel={`integration-fix ${props.id} ${check.id}`}
                        disabled={busy() !== null}
                        onPress={() => runIntegrationAction(props.id, fix()!.action)}
                      />
                    ) : null}
                  </View>
                );
              })}
            </View>
          )}
          {actions().length === 0 ? null : (
            <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel={`integration-actions ${props.id}`}>
              {actions().map((act) => (
                <ActionButton
                  small
                  icon="Play"
                  label={busy() === act.id ? t("settings.checking", "integrationCheck") : act.label}
                  accessibilityLabel={`integration-action ${props.id} ${act.id}`}
                  disabled={busy() !== null}
                  onPress={() => runIntegrationAction(props.id, act.id)}
                />
              ))}
            </View>
          )}
          {result() !== undefined ? (
            result()!.ok ? (
              result()!.detail ? (
                <Text class="text-xs text-muted-foreground" accessibilityLabel={`integration-action-detail ${props.id}`}>
                  {result()!.detail!}
                </Text>
              ) : null
            ) : (
              <ErrorBanner compact label={`integration-action-error ${props.id}`} text={result()!.error || result()!.detail || t("work.error")} />
            )
          ) : null}
        </View>
      )}
    </>
  );
}

const TOOL_TIPS: Record<string, string> = {
  web_search: "research.tool.web_search",
  read_url: "research.tool.read_url",
  resolve_library: "research.tool.resolve_library",
  query_docs: "research.tool.query_docs",
  search_code: "research.tool.search_code",
};

/** Per-tool switches stored in `settings.integrations.<id>.tools` (absent = enabled). */
function IntegrationTools(props: { id: "research" | "ida-pro"; tools: readonly string[]; collapsible?: boolean }) {
  const open = signal(props.collapsible !== true);
  const enabledCount = () => props.tools.filter((name) => toolEnabled(props.id, name)).length;
  const rows = () => (
    <View class="gap-1.5 px-5 pb-3.5" accessibilityLabel={`integration-tools-list ${props.id}`}>
      {props.tools.map((name) => (
        <View
          class={`min-w-0 flex-row flex-wrap items-center justify-between gap-2 bg-background/30 px-3 py-1.5 ${round("control")}`}
          accessibilityLabel={`integration-tool-row ${props.id} ${name}`}
        >
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <Text class="truncate font-mono text-xs text-foreground">{name}</Text>
            {TOOL_TIPS[name] ? <InfoHint label={name} text={t(TOOL_TIPS[name]!)} /> : null}
          </View>
          <Switch
            accessibilityLabel={`integration-tool ${props.id} ${name}`}
            checked={toolEnabled(props.id, name)}
            onChange={(checked) => patchIntegration(props.id, { tools: { [name]: checked } })}
          />
        </View>
      ))}
    </View>
  );
  if (props.collapsible !== true) {
    return (
      <View class="gap-1.5 border-t border-border/60 pt-2.5" accessibilityLabel={`integration-tools ${props.id}`}>
        <View class="flex-row items-center justify-between px-5">
          <Text class="text-xs font-medium text-muted-foreground">{t("builder.settings.tools")}</Text>
          <Text class="font-mono text-xs text-muted-foreground">{`${enabledCount()}/${props.tools.length}`}</Text>
        </View>
        {rows()}
      </View>
    );
  }
  return (
    <Collapsible
      open={open()}
      class="border-t border-border/60"
      content={rows()}
    >
      <Button
        accessibilityLabel={`integration-tools-toggle ${props.id}`}
        onPress={() => open.set(!open())}
        class={`w-full flex-row items-center justify-between gap-2 px-5 py-3 text-start hover:bg-accent/50 ${FOCUS}`}
      >
        <View class="flex-row items-center gap-2">
          <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs font-medium text-foreground">{t("builder.settings.tools")}</Text>
        </View>
        <Text class="font-mono text-xs text-muted-foreground">{`${enabledCount()}/${props.tools.length}`}</Text>
      </Button>
    </Collapsible>
  );
}

/**
 * Recessed sub-service probe row: keeps non-error probe details strictly inside `<Tip>` (`<HintBox>`)
 * and shows an inline `<ErrorBanner compact>` only when `checkState(id) === "failed"`.
 */
function CheckRow(props: { id: string; name: string }) {
  const state = (): CheckState | "checking" => (props.id === "rea" ? reaCheckState() : checkState(props.id));
  const detail = () => {
    if (props.id === "rea") return reaDetail();
    if (state() === "unchecked") return "";
    if (props.id === "context7" && state() === "failed") return t("free.status.unknown");
    const text = integrationStatus(props.id)?.detail ?? "";
    return stripSettingsHint(checkState(props.id), text);
  };
  return (
    <View class="gap-2" accessibilityLabel={`integration-check ${props.id}`}>
      <View class={`min-w-0 flex-row flex-wrap items-center justify-between gap-3 bg-background/50 px-3.5 py-2.5 ${round("card")}`}>
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <Text class="min-w-0 max-w-full truncate text-sm font-medium text-foreground">{props.name}</Text>
          <Tip tip={detail() === "" ? undefined : <HintBox text={detail()} wide />}>
            <CheckBadge id={props.id} />
          </Tip>
        </View>
        <Button
          accessibilityLabel={`${t("common.test")} ${props.name}`}
          onPress={() => checkIntegration(props.id)}
          disabled={isChecking(props.id)}
          class={`h-8 shrink-0 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Text class="text-xs font-medium text-primary">{isChecking(props.id) ? t("settings.checking", "integrationCheck") : t("common.test")}</Text>
        </Button>
      </View>
      {state() === "failed" && detail() !== "" ? (
        <ErrorBanner compact label={`integration-detail ${props.id}`} text={detail()} />
      ) : null}
    </View>
  );
}

/** Unified card shell for one integration group in the 2-column grid. */
function IntegrationCard(props: {
  title: string;
  icon: IconName;
  tone: GlyphTone;
  info?: string;
  action?: JSX.Element;
  label?: string;
  children?: JSX.Element;
}) {
  return (
    <View accessibilityLabel={props.label ?? `card ${props.title}`} class={`min-w-0 w-full max-w-full flex-col overflow-hidden border border-border/80 bg-card ${round("surface")}`} style={{ flexGrow: 1, flexShrink: 1, flexBasis: 340, minWidth: 0, maxWidth: "100%" }}>
      <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border/60 px-5 py-4">
        <View class="min-w-0 flex-1 flex-row items-center gap-3">
          <GlyphTile name={props.icon} tone={props.tone} />
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <Text class="min-w-0 max-w-full shrink text-sm font-semibold text-foreground">{props.title}</Text>
            <InfoHint label={props.title} text={props.info} />
          </View>
        </View>
        {props.action === undefined ? null : <View class="shrink-0 flex-row items-center">{props.action}</View>}
      </View>
      {props.children}
    </View>
  );
}

// ---- Jev test ---------------------------------------------------------------------------------
//
// `integrations.jev.test`, a post with no data, runs one real TypeSafe request in the shell (the
// chosen `jevProvider` first, then the legacy order) and answers with the `integrations.jev.test`
// event (`JevStatus`): the provider that answered, its model and the latency, or the legacy
// sentence saying why nobody did. One flight at a time; the button frees itself if the shell
// never answers.

/** Three providers of up to 20 s each: the shell's answer can take a minute. */
const JEV_WINDOW_MS = 70_000;
const jevTesting = signal(false);
const jevStatus = signal<JevStatus | null>(null);
let jevTimer: ReturnType<typeof setTimeout> | null = null;

function jevIdle(): void {
  if (jevTimer !== null) clearTimeout(jevTimer);
  jevTimer = null;
  jevTesting.set(false);
}

/** Asks the shell for one probe; a second press while one runs is refused. */
export function testJev(): void {
  if (jevTesting()) return;
  jevTesting.set(true);
  jevStatus.set(null);
  try {
    host.post("integrations.jev.test", {});
  } catch {
    jevIdle();
    return;
  }
  jevTimer = setTimeout(jevIdle, JEV_WINDOW_MS);
}

/** The `integrations.jev.test` event; a payload without a boolean `ok` is not a result and is ignored. */
function readJevStatus(value: unknown): JevStatus | null {
  const data = obj(value);
  if (typeof data.ok !== "boolean") return null;
  return {
    ok: data.ok,
    model: str(data.model),
    provider: typeof data.provider === "string" ? data.provider : null,
    latencyMs: num(data.latencyMs),
    error: typeof data.error === "string" ? data.error : null,
  };
}

function applyJevStatus(value: unknown): void {
  const status = readJevStatus(value);
  if (status === null) return;
  jevStatus.set(status);
  jevIdle();
}

/** Wires the `integrations.jev.test` event. Called once, from the root. */
export function connectJevProbe(): void {
  host.on<unknown>("integrations.jev.test", applyJevStatus);
}

/** The provider's literal error when the last probe failed with one. */
function jevProbeFailure(): string {
  const status = jevStatus();
  if (status === null || status.ok) return "";
  return (status.error ?? "").trim();
}

/** The last answer in the legacy's words: the provider and model that answered, or why nobody did. */
function jevText(): string {
  if (jevTesting()) return t("integrations.jev.testing");
  const status = jevStatus();
  if (status === null) return "";
  if (!status.ok) return status.error || t("integrations.jev.noAnswer");
  const ms = status.latencyMs === undefined ? "?" : status.latencyMs;
  return status.provider
    ? fmt(t("integrations.jev.readyProvider"), { provider: jevLabel(status.provider), model: status.model, ms })
    : fmt(t("integrations.jev.ready"), { model: status.model, ms });
}

/** The Jev Test of the legacy card: the label, the button and the answer underneath. */
function JevTestRow() {
  return (
    <View accessibilityLabel="jev-test">
      <Row label="TypeSafe/Jev" inline>
        <Button
          accessibilityLabel={`${t("common.test", "settings")} TypeSafe/Jev`}
          onPress={testJev}
          disabled={jevTesting()}
          class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Text class="text-xs font-medium text-primary">{t("common.test", "settings")}</Text>
        </Button>
      </Row>
      {jevProbeFailure() === "" ? null : (
        <View class="px-5 pt-3">
          <TonePanel tone="warning" icon="TriangleAlert" label="jev-test-error">
            <Text class="text-xs text-foreground">{jevProbeFailure()}</Text>
          </TonePanel>
        </View>
      )}
      {jevProbeFailure() !== "" || jevText() === "" ? null : (
        <Text class="px-5 pt-2 text-xs text-muted-foreground" accessibilityLabel="jev-test-result">
          {jevText()}
        </Text>
      )}
    </View>
  );
}

export function Integrations() {
  checkIntegrationsOnOpen();
  effect(() => {
    untracked(() => {
      if (!toolingStatusLoaded() && !toolingStatusBusy()) fetchToolingStatus();
    });
  });
  const idaConfigOpen = signal(false);
  const researchConfigOpen = signal(false);
  const text = (id: string, key: string, label: string, help?: string, validate?: (text: string) => string | null) => (
    <Row label={label} help={help} stacked>
      <CommitField label={label} value={str(obj(integration(id).config)[key])} width="w-full" validate={validate} onCommit={(value) => patchIntegration(id, { config: { [key]: value } })} />
    </Row>
  );
  let previousJevProvider: string | null = null;
  effect(() => {
    const provider = settingStr("jevProvider");
    if (provider === previousJevProvider) return;
    previousJevProvider = provider;
    if (provider === "freellmapi") untracked(fetchJevDecisionModels);
  });
  /** Chat models in `snapshot.providers` never feed this list: only FreeLLMAPI's decision models do. */
  const jevModelChoices = () =>
    modelOptions([[{ value: "auto", label: t("usage.quotaAuto") }], jevDecisionModels()], settingStr("jevFreeModel"));
  const jevModelsBusy = (): boolean => jevDecisionModelsBusy();
  const jevModelsError = (): string | null => jevDecisionModelsError();
  const detectJevModels = (): void => fetchJevDecisionModels();
  return (
    <View class="flex-row flex-wrap gap-4" accessibilityLabel="section-integrations">
      <IntegrationCard
        title={t("research.title")}
        icon="Globe"
        tone="primary"
        info={t("research.detail")}
        action={
          <Switch
            accessibilityLabel={t("research.title")}
            checked={integration("research").enabled === true}
            onChange={(enabled) => patchIntegration("research", { enabled })}
          />
        }
      >
        <View class="gap-2.5 px-5 py-3.5">
          <CheckRow id="searxng" name="SearXNG" />
          <CheckRow id="context7" name="Context7" />
        </View>
        <View class="flex-row flex-wrap items-center gap-2 px-5 pb-3.5" accessibilityLabel="research-actions">
          <ActionButton
            small
            icon="RefreshCw"
            label={t("setup.checkAgain")}
            accessibilityLabel="research-check"
            disabled={integrationChecking().includes("research")}
            onPress={() => checkIntegration("research")}
          />
          <ActionButton
            small
            icon="Download"
            label={t("research.action.install.label")}
            accessibilityLabel="research-install"
            disabled={Boolean(integrationActionBusy().research)}
            onPress={() => runIntegrationAction("research", "install-searxng")}
          />
          <ActionButton
            small
            icon="RefreshCw"
            label={t("research.action.update.label")}
            accessibilityLabel="research-update"
            disabled={Boolean(integrationActionBusy().research)}
            onPress={() => runIntegrationAction("research", "update-searxng")}
          />
        </View>
        <Collapsible
          open={researchConfigOpen()}
          reveal
          class="mt-auto border-t border-border/60"
          content={
            <View accessibilityLabel="research-config">
              {text("research", "searxngUrl", t("research.field.searxngUrl.label"), t("research.field.searxngUrl.hint"), urlProblem)}
              <HttpWarning id="searxng" url={str(obj(integration("research").config).searxngUrl)} />
              <SecretRow slot="context7" label={t("research.field.context7Key.label")} />
              <IntegrationExtras id="research" />
              <IntegrationTools id="research" tools={RESEARCH_TOOLS} collapsible />
            </View>
          }
        >
          <Button
            accessibilityLabel="research-config-toggle"
            selected={researchConfigOpen()}
            onPress={() => researchConfigOpen.set(!researchConfigOpen())}
            class={`w-full flex-row items-center justify-between gap-2 px-5 py-3 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
          >
            <View class="flex-row items-center gap-2">
              <Glyph name={researchConfigOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs font-medium text-foreground">{`${t("research.title")} · ${t("providers.configure")}`}</Text>
            </View>
          </Button>
        </Collapsible>
      </IntegrationCard>

      <IntegrationCard
        title={t("settings.integrationsDecisions")}
        icon="Bot"
        tone="violet"
      >
        <View class="pb-4">
          <SettingSwitch field="jevEnabled" label={t("integrations.jev.enable")} />
          <SettingSelect
            field="jevProvider"
            label={t("integrations.jev.provider")}
            options={jevProviders().map((value) => ({ value, label: jevLabel(value) }))}
            stacked
          />
          {settingStr("jevProvider") === "freellmapi" ? (
            <Row label={t("integrations.jev.freeModel")} stacked>
              <View class="min-w-0 gap-1">
                <View class="min-w-0 w-64 max-w-full flex-row items-center gap-1.5">
                  <View class="min-w-0 flex-1">
                    <SearchableSelect
                      compact
                      openKey="jev-free-model"
                      label={t("integrations.jev.freeModel")}
                      value={settingStr("jevFreeModel")}
                      options={jevModelChoices()}
                      placeholder={t("usage.quotaAuto")}
                      onChange={(jevFreeModel) => saveSettings({ jevFreeModel })}
                    />
                  </View>
                  <IconButton
                    icon="RefreshCw"
                    label="jev-load-models"
                    hint={t("providers.loadModels")}
                    disabled={jevModelsBusy()}
                    onPress={detectJevModels}
                    boxClass="size-8"
                  />
                </View>
                {jevModelsBusy() ? (
                  <Text class="text-xs text-muted-foreground" accessibilityLabel="jev-models-busy">
                    {t("integrations.local.working")}
                  </Text>
                ) : null}
                {jevModelsError() === null ? null : <ErrorBanner compact label="jev-models-error" text={jevModelsError()!} />}
              </View>
            </Row>
          ) : null}
          <JevTestRow />
          {jevProbeFailure() === "" && jevWithoutKey() ? (
            <View class="px-5 pt-3">
              <TonePanel tone="warning" icon="TriangleAlert" label="jev-no-key">
                <Text class="text-xs text-foreground">{t("integrations.jev.missingKey")}</Text>
              </TonePanel>
            </View>
          ) : null}
        </View>
      </IntegrationCard>

      <IntegrationCard
        title="IDA Pro"
        icon="Plug"
        tone="warning"
        info={t("ida.summary")}
        action={
          <Switch
            accessibilityLabel="IDA Pro"
            checked={integration("ida-pro").enabled === true}
            onChange={(enabled) => patchIntegration("ida-pro", { enabled })}
          />
        }
      >
        <View class="gap-2.5 px-5 py-3.5">
          <CheckRow id="ida-pro" name="IDA Pro" />
        </View>
        <Collapsible
          open={idaConfigOpen()}
          reveal
          class="mt-auto border-t border-border/60"
          content={
            <View accessibilityLabel="ida-pro-config">
              {text("ida-pro", "userDir", t("ida.field.userDir.label"), t("ida.field.userDir.hint"))}
              <IntegrationTools id="ida-pro" tools={IDA_PRO_TOOLS} collapsible />
            </View>
          }
        >
          <Button
            accessibilityLabel="ida-pro-config-toggle"
            selected={idaConfigOpen()}
            onPress={() => idaConfigOpen.set(!idaConfigOpen())}
            class={`w-full flex-row items-center justify-between gap-2 px-5 py-3 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
          >
            <View class="flex-row items-center gap-2">
              <Glyph name={idaConfigOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs font-medium text-foreground">{`IDA Pro · ${t("providers.configure")}`}</Text>
            </View>
          </Button>
        </Collapsible>
      </IntegrationCard>

      <IntegrationCard
        title={t("settings.integrationsRea")}
        icon="Network"
        tone="success"
        info={t("settings.help.rea")}
      >
        <View class="gap-2.5 px-5 py-3.5" accessibilityLabel="integration-rea-card">
          <CheckRow id="rea" name="REA" />
          {reaDetailShown() ? (
            <Text class="text-xs text-muted-foreground" accessibilityLabel="rea-detail">{reaDetail()}</Text>
          ) : null}
          <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel="rea-integrations-actions">
            {reaAction() !== null ? (
              <ActionButton
                small
                icon={reaAction() === "reinstall" ? "Wrench" : "Download"}
                label={reaAction() === "reinstall" ? t("tooling.reinstall") : t("settings.malwareLab.step.install")}
                accessibilityLabel={reaAction() === "reinstall" ? "rea-integrations-reinstall" : "rea-integrations-install"}
                disabled={!reaTool() || !reaTool()!.installable || toolLocked("rea")}
                hint={!reaTool() || !reaTool()!.installable ? t("tooling.notInstallable") : undefined}
                onPress={() => installTooling("rea")}
              />
            ) : null}
            {reaTool() !== undefined ? (
              <ActionButton
                small
                icon="ShieldCheck"
                label={t("runtime.checkLabel")}
                accessibilityLabel="rea-integrations-verify"
                disabled={toolLocked("rea") || !toolingStatusLoaded()}
                onPress={() => verifyTooling("rea")}
              />
            ) : null}
          </View>
          {reaTool() !== undefined ? renderToolingState("rea", reaTool()) : null}
          {reaVersion() ? (
            <Fact label={t("settings.version")} value={reaVersion()} mono />
          ) : null}
        </View>
      </IntegrationCard>

      <View class="min-w-0 w-full max-w-full">
        <FreeChain />
      </View>

      <View class="min-w-0 w-full max-w-full">
        <ResourceCatalog />
      </View>
    </View>
  );
}

// ---- Assets and engines -----------------------------------------------------------------------

const KINDS = ["image", "video", "model"] as const;
const PROVIDERS: [SecretSlot, string][] = [
  ["fal", "fal"],
  ["higgsfield", "Higgsfield"],
  ["elevenlabs", "ElevenLabs"],
];

const ASSET_KEY_URLS: Record<string, string> = {
  fal: "https://fal.ai/dashboard/keys",
  higgsfield: "https://higgsfield.ai",
  elevenlabs: "https://elevenlabs.io/app/settings/api-keys",
};

const FAL_MODELS_URL = "https://fal.ai/models";

function openAssetKeyUrl(url: string | undefined): void {
  if (url !== undefined && /^https:\/\//i.test(url)) void openUrl(url).catch(() => undefined);
}

function Workflows() {
  const list = (): Obj[] => (Array.isArray(settings().mediaWorkflows) ? (settings().mediaWorkflows as unknown[]).map(obj) : []);
  const name = signal("");
  const graph = signal("");
  const kind = signal<string>("image");
  const problem = signal<string | null>(null);
  const add = () => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(graph());
    } catch {
      parsed = null;
    }
    if (name().trim() === "" || Object.keys(obj(parsed)).length === 0) {
      problem.set(t("assets.workflowInvalid"));
      return;
    }
    problem.set(null);
    saveSettings({ mediaWorkflows: [...(settings().mediaWorkflows as unknown[] ?? []), { id: `wf-${Date.now().toString(36)}`, name: name().trim(), kind: kind(), graph: parsed }] });
    name.set("");
    graph.set("");
  };
  const field = `h-8 border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`;
  return (
    <View class="min-w-0" accessibilityLabel="assets-workflows">
      {list().length === 0 ? <Text class="border-b border-border/60 px-5 py-3 text-xs text-muted-foreground">{t("chatGen.noWorkflow")}</Text> : null}
      {list().map((entry, i) => (
        <View class="flex-row items-center gap-3 border-b border-border/60 px-5 py-2.5" accessibilityLabel={`workflow ${str(entry.id)}`}>
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-sm text-foreground">{str(entry.name) || str(entry.id)}</Text>
            <Text class="text-xs text-muted-foreground">{`${str(entry.kind)} · ${str(entry.id)}`}</Text>
          </View>
          <Button
            accessibilityLabel={`${t("common.remove", "workflow")} ${i + 1}`}
            onPress={() => saveSettings({ mediaWorkflows: list().filter((_, at) => at !== i) })}
            class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Text class="text-xs font-medium text-foreground">{t("common.remove", "workflow")}</Text>
          </Button>
        </View>
      ))}
      <View class="gap-2.5 px-5 py-3">
        <Input accessibilityLabel={t("assets.workflowName")} value={name()} placeholder={t("assets.workflowName")} onChange={(e) => name.set(e.value)} class={field} />
        <ChipGroup field="mediaWorkflowKind" value={kind()} start options={KINDS.map((value) => ({ value, label: t(`asKind_${value}`) }))} onChange={(value) => kind.set(value)} />
        <Input accessibilityLabel={t("assets.workflowPlaceholder")} value={graph()} placeholder={t("assets.workflowPlaceholder")} onChange={(e) => graph.set(e.value)} class={field} />
        {problem() === null ? null : (
          <ErrorBanner compact label="workflow problem" text={problem() ?? ""} />
        )}
        <View class="items-start">
          <Button accessibilityLabel={t("assets.workflowAdd")} onPress={add} class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}>
            <Text class="text-xs font-medium text-primary">{`+ ${t("assets.workflowAdd")}`}</Text>
          </Button>
        </View>
      </View>
    </View>
  );
}

/** The reason shown under a probe's pill, in the legacy's words; empty when the engine is ready. */
function engineReason(test: EngineTest, name: string): string {
  switch (test.status) {
    case "ready":
      return "";
    case "not-installed":
      return fmt(t("builder.reason.cli"), { program: name });
    case "not-local":
      return t("main.error.localOnly");
    case "no-url":
    case "invalid-url":
      return t("np.urlInvalid");
    default:
      return str(test.error);
  }
}

/** The card's memory, who holds it, and the one action worth offering: ask the engines to give it back. */
function GpuMemory() {
  const readingOf = (source: GpuAdapterReading | GpuCardStatus): GpuCardReading => {
    const total = num(source.totalMiB);
    const used = num(source.usedMiB);
    const free = num(source.freeMiB);
    return {
      name: str(source.name).trim(),
      backend: str(source.backend).trim(),
      unified: source.unified === true,
      detail: str(source.detail).trim(),
      total: total !== undefined && total > 0 ? total : null,
      used: used !== undefined && used >= 0 ? used : null,
      free: free !== undefined && free >= 0 ? free : null,
      holders: (source.holders ?? []).filter((holder) => holder.usedMiB >= HOLDER_FLOOR_MIB),
    };
  };
  const readings = (): GpuCardReading[] => {
    const status = gpu();
    if (status === null || status.available !== true) return [];
    if (status.adapters !== undefined && status.adapters.length > 0) return status.adapters.map((adapter) => readingOf(adapter));
    return [readingOf(status)];
  };
  const refused = (): string | null => {
    const status = gpu();
    return status !== null && status.available === false ? str(status.error).trim() : null;
  };
  const osName = (): string => {
    const reported = str(gpu()?.platform).trim().toLowerCase();
    return reported !== "" ? reported : platform.os;
  };
  const macos = (): boolean => {
    const os = osName();
    return os === "macos" || os === "darwin";
  };
  const windows = (): boolean => {
    const os = osName();
    return os === "windows" || os === "win32";
  };
  const unified = (): boolean => readings().some((reading) => reading.unified) || gpu()?.unified === true;
  /** Freeing asks the local model server and ComfyUI to release memory; it is offered when memory is readable and not shared system memory. */
  const canRelease = (): boolean => {
    if (macos() || unified()) return false;
    return readings().length > 0;
  };
  const infoParts = (reading: GpuCardReading): string[] => {
    const isDisplay = (value: string): boolean => value.toLowerCase().includes("color lcd");
    const parts: string[] = [];
    const push = (value: string): void => {
      if (value === "" || isDisplay(value)) return;
      if (parts.some((part) => part.toLowerCase() === value.toLowerCase())) return;
      parts.push(value);
    };
    const safeName = reading.name !== "" && !isDisplay(reading.name) ? reading.name : "";
    const nameInDetail = safeName !== "" && reading.detail.toLowerCase().includes(safeName.toLowerCase());
    if (safeName !== "" && !nameInDetail) push(safeName);
    push(reading.backend);
    push(reading.detail);
    return parts;
  };
  const infoLines = (): { key: string; parts: string[] }[] =>
    readings().map((reading, index) => ({ key: String(index), parts: infoParts(reading) })).filter((line) => line.parts.length > 0);
  const gpuNone = (): string => t("tui.settings.gpuNone");
  const tight = (reading: GpuCardReading): boolean => reading.free !== null && reading.free < 2_048;
  const usedPercent = (reading: GpuCardReading): number =>
    reading.used === null || reading.total === null || reading.total <= 0 ? 0 : Math.min(100, Math.round((reading.used / reading.total) * 100));
  const hasNumbers = (reading: GpuCardReading): boolean => reading.total !== null || reading.used !== null || reading.free !== null;
  const holdersText = (reading: GpuCardReading): string =>
    reading.holders.length === 0 ? t("assets.gpu.noHolders") : `${t("assets.gpu.holders")}: ${reading.holders.map((holder) => `${holderName(holder.name)} ${gb(holder.usedMiB)}`).join(" · ")}`;
  const memoryLabel = (key: string, value: number | null): string => `${t(key)} ${value === null ? "—" : gb(value)}`;
  const readout = () => {
    const list = readings();
    if (list.length > 0) {
      const multiple = list.length > 1;
      return (
        <View class="w-full min-w-0 gap-2">
          {list.map((reading, index) => (
            <View class={`min-w-0 gap-1 ${multiple && index > 0 ? "border-t border-border/50 pt-2" : ""}`} accessibilityLabel={multiple ? `gpu-adapter-${index}` : "gpu-adapter"}>
              <View class="flex-row flex-wrap items-baseline gap-x-4 gap-y-1">
                <Text class="text-sm font-medium text-foreground" accessibilityLabel={index === 0 ? "gpu-free" : `gpu-free-${index}`}>{memoryLabel("assets.gpu.free", reading.free)}</Text>
                <Text class="text-xs text-muted-foreground" accessibilityLabel={index === 0 ? "gpu-used-value" : `gpu-used-value-${index}`}>{memoryLabel("assets.gpu.used", reading.used)}</Text>
                <Text class="text-xs text-muted-foreground" accessibilityLabel={index === 0 ? "gpu-total" : `gpu-total-${index}`}>{memoryLabel("assets.gpu.total", reading.total)}</Text>
                {reading.unified ? <Badge text={t("resource.unified")} tone="neutral" /> : null}
                {tight(reading) ? <Badge text={t("assets.gpu.tight")} tone="warning" /> : null}
              </View>
              {hasNumbers(reading) || reading.holders.length > 0 ? (
                <Text class="text-xs text-muted-foreground">{holdersText(reading)}</Text>
              ) : null}
            </View>
          ))}
        </View>
      );
    }
    const status = gpu();
    if (status !== null && status.available === true) {
      return <Text class="text-xs text-muted-foreground" accessibilityLabel="gpu-state">{macos() ? gpuNone() : t("common.ready")}</Text>;
    }
    // No reading yet, no driver, or no answer: the card says which, never a number it does not have.
    const reason = refused();
    if (reason === null) {
      return <Text class="text-xs text-muted-foreground" accessibilityLabel="gpu-state">{gpuReading() ? t("settings.checking", "integrationCheck") : t("settings.updateNotChecked")}</Text>;
    }
    if (macos() || windows()) {
      return (
        <View class="min-w-0 gap-0.5">
          <Text class="text-xs" style={{ color: token("warning") }} accessibilityLabel="gpu-unavailable">{gpuNone()}</Text>
        </View>
      );
    }
    return (
      <View class="min-w-0 gap-0.5">
        <Text class="text-xs" style={{ color: token("warning") }} accessibilityLabel="gpu-unavailable">{t("assets.gpu.unavailable")}</Text>
        {reason === "" ? null : <Text class="text-xs text-muted-foreground" accessibilityLabel="gpu-error">{reason}</Text>}
      </View>
    );
  };
  return (
    <View class="gap-2 border-b border-border/60 px-4 py-3" accessibilityLabel="gpu-memory">
      <View class="flex-row flex-wrap items-center gap-3">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-4 gap-y-1">{readout()}</View>
        {canRelease() ? (
          <Button
            accessibilityLabel={t("assets.gpu.release")}
            onPress={releaseGpu}
            disabled={gpuReading() || gpuFreeing()}
            class={`h-8 shrink-0 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Text class="text-xs font-medium text-primary">{gpuFreeing() ? t("settings.checking", "integrationCheck") : t("assets.gpu.release")}</Text>
          </Button>
        ) : null}
      </View>
      {infoLines().length > 0 ? (
        <View class="min-w-0 gap-0.5" accessibilityLabel="gpu-info">
          {infoLines().map((line) => (
            <Text class="text-xs text-muted-foreground" accessibilityLabel={`gpu-info-${line.key}`}>{line.parts.join(" · ")}</Text>
          ))}
        </View>
      ) : null}
      {readings().map((reading, index) => reading.used !== null && reading.total !== null && reading.total > 0 ? (
        <Meter wide value={usedPercent(reading)} scale={100} tone={tight(reading) ? "warning" : "primary"} label={index === 0 ? "gpu-used" : `gpu-used-${index}`} />
      ) : null)}
      {gpuNote() === null ? null : (
        <Text class={gpuNote() === "freed" ? "text-xs" : "text-xs text-muted-foreground"} style={gpuNote() === "freed" ? { color: token("success") } : undefined}>
          {gpuNote() === "freed" ? t("assets.gpu.freed") : t("assets.gpu.nothing")}
        </Text>
      )}
    </View>
  );
}

/** One compact media engine row with inline expandable configuration (URL, model/voice, lifecycle). */
function EngineRow(props: { engine: (typeof ENGINES)[number] }) {
  const expanded = signal(false);
  const urlDraft = signal<string | null>(null);
  const stored = () => engine(props.engine.id);
  const url = () => urlDraft() ?? str(stored().url);
  const model = () => str(stored().model);
  const result = (): EngineTest | undefined => engineTests()[props.engine.id];
  const testing = (): boolean => engineTesting().includes(props.engine.id);
  const reason = (): string => {
    const last = result();
    return testing() || last === undefined ? "" : engineReason(last, props.engine.label);
  };
  return (
    <View class="border-t border-border/60" accessibilityLabel={`asset-engine-row ${props.engine.id}`}>
      <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2 px-4 py-2.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-2">
          <Text class="line-clamp-1 min-w-0 text-sm font-medium text-foreground">{props.engine.label}</Text>
          {testing() ? (
            <Badge text={t("settings.checking", "integrationCheck")} />
          ) : result() !== undefined ? (
            <Badge text={result()?.status === "ready" ? t("assets.engineReady") : t("assets.engineDown")} tone={result()?.status === "ready" ? "success" : "warning"} />
          ) : (
            <EngineStatus id={props.engine.id} />
          )}
        </View>
        <View class="ms-auto min-w-0 flex-row flex-wrap items-center justify-end gap-2">
          <Switch
            accessibilityLabel={props.engine.label}
            checked={stored().enabled === true}
            onChange={(enabled) => patchEngine(props.engine.id, { enabled })}
          />
          <Button
            accessibilityLabel={`${t("assets.engineTest")} ${props.engine.label}`}
            disabled={testing()}
            onPress={() => testEngine(props.engine.id, url(), model())}
            class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Text class="text-xs font-medium text-primary">{testing() ? t("settings.checking", "integrationCheck") : t("assets.engineTest")}</Text>
          </Button>
          <Button
            accessibilityLabel={`configure-engine ${props.engine.id}`}
            selected={expanded()}
            onPress={() => expanded.set(!expanded())}
            class={`h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
            selectedStyle={{ borderColor: token("primary") }}
          >
            <Text class="text-xs font-medium text-foreground">{t("providers.configure")}</Text>
          </Button>
        </View>
      </View>
      {reason() === "" ? null : (
        <Text class="px-4 pb-2 text-xs text-muted-foreground" accessibilityLabel={`${props.engine.label} test reason`}>
          {reason()}
        </Text>
      )}
      {expanded() ? (
        <View class="border-t border-border/60 bg-background/40" accessibilityLabel={`asset-engine-config ${props.engine.id}`}>
          <Row label={`${props.engine.label} · ${t("assets.engineUrl")}`}>
            <CommitField
              label={`${props.engine.label} · ${t("assets.engineUrl")}`}
              value={str(stored().url)}
              width="w-64 max-w-full"
              validate={urlProblem}
              onDraft={(text) => urlDraft.set(text)}
              onCommit={(value) => patchEngine(props.engine.id, { url: value })}
            />
          </Row>
          {props.engine.id === "comfyui" ? <HttpWarning id="comfyui" url={str(stored().url)} /> : null}
          <Row label={`${props.engine.label} · ${t(props.engine.modelKey)}`}>
            <View class="min-w-0 flex-row flex-wrap items-center gap-2">
              <View class="w-64 max-w-full min-w-0">
                <SearchableSelect
                  compact
                  openKey={`engine-model-${props.engine.id}`}
                  label={`${props.engine.label} · ${t(props.engine.modelKey)}`}
                  value={model()}
                  options={modelOptions([result()?.choices ?? []], model())}
                  placeholder={t(props.engine.modelKey)}
                  onChange={(value) => patchEngine(props.engine.id, { model: value })}
                />
              </View>
              {(result()?.choices?.length ?? 0) === 0 || testing() ? (
                <ActionButton
                  small
                  icon="RefreshCw"
                  label={t("integrations.local.detect")}
                  accessibilityLabel={`engine-detect-${props.engine.id}`}
                  disabled={testing()}
                  onPress={() => testEngine(props.engine.id, url(), model())}
                />
              ) : null}
            </View>
          </Row>
          <SwitchRow label={t("integrations.local.onDemand")} checked={stored().startOnDemand !== false} onChange={(startOnDemand) => patchEngine(props.engine.id, { startOnDemand })} />
          <IdleStopField value={String(num(stored().idleStopMinutes) ?? 5)} onCommit={(value) => patchEngine(props.engine.id, { idleStopMinutes: Number(value) })} />
        </View>
      ) : null}
    </View>
  );
}

function isAbsoluteScultaPath(value: string): boolean {
  return value.startsWith("/") || /^[A-Za-z]:[\\/]/.test(value) || value.startsWith("\\\\");
}

function scultaPathProblem(value: string): string | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;
  return isAbsoluteScultaPath(trimmed) ? null : fmt(t("main.error.relativePath"), { path: trimmed });
}

const SCULTA_SOURCE_URL = "https://github.com/wrong-nebula/sculta";

function openScultaSource(): void {
  if (/^https:\/\//i.test(SCULTA_SOURCE_URL)) void openUrl(SCULTA_SOURCE_URL).catch(() => undefined);
}

const scultaPlatform = (): string => {
  const reported = scultaStatus()?.platform ?? "";
  return reported !== "" ? reported : platform.os;
};

/** Resolved binary path, else the pinned data-folder location (never a Linux placeholder). */
const scultaBinaryPath = (): string => {
  const status = scultaStatus();
  if (status !== null && status.binaryPath !== "") return status.binaryPath;
  const dir = snapshot().dataDir.trim();
  if (dir === "") return "";
  const base = dir.replace(/[\\/]+$/, "");
  const exe = scultaPlatform() === "windows" ? ".exe" : "";
  return `${base}/sculta/bin/sculta-mcp${exe}`;
};

/**
 * The Sculta installer card shown in Builder and Assets: status, version and real path,
 * honest isolation note, GPL-3.0-or-later notice with a source link, and the explicit Install /
 * Verify / Refresh actions (Reinstall once available). Nothing downloads until a button is pressed.
 */
function ScultaCard(props: { showOverride?: boolean }) {
  let lastPath: string | null = null;
  effect(() => {
    const path = settingStr("scultaMcpPath");
    if (path === lastPath) return;
    lastPath = path;
    untracked(refreshScultaStatus);
  });
  const availability = (): { text: string; tone: "neutral" | "info" | "ok" | "warn"; icon: IconName } => {
    if (scultaInstallBusy()) return { text: t("sculta.installer.installing"), tone: "info", icon: "Loader2" };
    if (scultaVerifyBusy()) return { text: t("sculta.installer.verifying"), tone: "info", icon: "Loader2" };
    const status = scultaStatus();
    if (status === null) return { text: t("settings.checking"), tone: "neutral", icon: "Loader2" };
    if (status.available) return { text: t("update.status.available"), tone: "ok", icon: "Check" };
    return { text: t("builder.settings.unavailable"), tone: "warn", icon: "CircleSlash" };
  };
  const expected = (): string => scultaStatus()?.expectedVersion || "0.4.7";
  const installed = (): boolean => scultaStatus()?.available === true;
  const actionBusy = (): boolean => scultaInstallBusy() || scultaVerifyBusy();
  const versionText = (): string => {
    const status = scultaStatus();
    if (status === null) return "";
    const version = (status.version ?? "").trim();
    return version !== "" ? version : fmt(t("builder.settings.expected"), { version: status.expectedVersion || expected() });
  };
  const isolation = (): string => scultaStatus()?.isolation ?? "";
  const isolationNote = (): string => {
    if (isolation() === "bwrap") return t("sculta.installer.isolationBwrap");
    if (isolation() === "sandbox-exec") return t("sculta.installer.isolationSandboxExec");
    if (isolation() === "appcontainer") return t("sculta.installer.isolationAppContainer");
    if (isolation() === "unsupported") return t("sculta.installer.isolationUnsupported");
    return "";
  };
  const sandboxUnavailable = (): boolean => isolation() === "unsupported" || scultaStatus()?.code === "sandbox-unavailable";
  const statusMessage = (): string => {
    const current = scultaStatus();
    if (current === null) return "";
    if (current.message !== undefined && current.message !== "") return current.message;
    return sandboxUnavailable() ? t("sculta.installer.sandboxUnavailable") : "";
  };
  const resultText = (): string => {
    const current = scultaActionResult();
    if (current === null) return "";
    if (current.message !== undefined && current.message !== "") return current.message;
    if (current.ok) return t(current.kind === "install" ? "sculta.installer.installed" : "sculta.installer.verified");
    if (current.code === "sandbox-unavailable") return t("sculta.installer.sandboxUnavailable");
    return t(current.kind === "install" ? "sculta.installer.installFailed" : "sculta.installer.verifyFailed");
  };
  const path = (): string => scultaBinaryPath();
  return (
    <SectionCard
      title="Sculta"
      icon="boxes"
      action={<Badge label="sculta-mcp-availability" text={availability().text} tone={availability().tone} icon={availability().icon} />}
    >
      <View class="gap-3 px-5 py-4" accessibilityLabel="sculta-settings">
        {props.showOverride === true ? (
          <View class="gap-1">
            <View class="flex-row items-center gap-1">
              <Text class="text-sm text-foreground">{t("builder.settings.binary")}</Text>
              <InfoHint label="Sculta" text={fmt(t("builder.settings.expected"), { version: expected() })} />
            </View>
            <CommitField
              label={`Sculta · ${t("builder.settings.binary")}`}
              value={settingStr("scultaMcpPath")}
              width="w-full"
              placeholder={path()}
              validate={scultaPathProblem}
              onCommit={(scultaMcpPath) => saveSettings({ scultaMcpPath })}
            />
          </View>
        ) : null}
        <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel="sculta-mcp-status">
          {installed() ? (
            <ActionButton
              small
              icon="Download"
              label={scultaInstallBusy() ? t("sculta.installer.installing") : t("sculta.installer.reinstall")}
              accessibilityLabel="sculta-reinstall"
              disabled={actionBusy()}
              hint={fmt(t("sculta.installer.installHint"), { version: expected() })}
              onPress={installSculta}
            />
          ) : (
            <ActionButton
              small
              primary
              icon="Download"
              label={scultaInstallBusy() ? t("sculta.installer.installing") : t("sculta.installer.install")}
              accessibilityLabel="sculta-install"
              disabled={actionBusy()}
              hint={fmt(t("sculta.installer.installHint"), { version: expected() })}
              onPress={installSculta}
            />
          )}
          <ActionButton
            small
            icon="ShieldCheck"
            label={scultaVerifyBusy() ? t("sculta.installer.verifying") : t("sculta.installer.verify")}
            accessibilityLabel="sculta-verify"
            disabled={actionBusy()}
            onPress={verifySculta}
          />
          <ActionButton
            small
            icon="RefreshCw"
            label={t("sculta.installer.refresh")}
            accessibilityLabel="sculta-refresh"
            disabled={scultaStatusChecking() || actionBusy()}
            onPress={refreshScultaStatus}
          />
        </View>
        {scultaActionResult() === null ? null : scultaActionResult()!.ok ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel="sculta-action-result">{resultText()}</Text>
        ) : (
          <ErrorBanner compact label="sculta-action-error" text={resultText()} />
        )}
        <View class="gap-1" accessibilityLabel="sculta-status">
          {versionText() !== "" ? (
            <View class="flex-row flex-wrap items-center gap-2">
              <Text class="text-xs text-muted-foreground">{t("settings.version")}</Text>
              <Text class="font-mono text-xs text-foreground" accessibilityLabel="sculta-mcp-version">{versionText()}</Text>
            </View>
          ) : null}
          {path() !== "" ? (
            <View class="min-w-0 gap-1">
              <Text class="text-xs text-muted-foreground">{t("builder.settings.binary")}</Text>
              <Tip tip={fullTip(path())} class="w-full min-w-0">
                <Text class="line-clamp-1 min-w-0 font-mono text-xs text-foreground" accessibilityLabel="sculta-mcp-binary">{path()}</Text>
              </Tip>
            </View>
          ) : null}
          {isolation() !== "" ? (
            <View class="gap-1" accessibilityLabel="sculta-isolation">
              <Text class="text-xs text-muted-foreground" accessibilityLabel="sculta-mcp-isolation">{fmt(t("sculta.isolation"), { mode: isolation() })}</Text>
              {isolationNote() === "" ? null : isolation() === "unsupported" ? (
                <TonePanel tone="warning" icon="TriangleAlert" label="sculta-isolation-warning">
                  <Text class="text-xs text-foreground">{isolationNote()}</Text>
                </TonePanel>
              ) : (
                <Text class="text-xs text-muted-foreground" accessibilityLabel="sculta-isolation-note">{isolationNote()}</Text>
              )}
            </View>
          ) : null}
          {statusMessage() ? (
            <Text
              class={sandboxUnavailable() || scultaStatus()?.available === false ? "text-xs text-warning" : "text-xs text-muted-foreground"}
              accessibilityLabel="sculta-mcp-message"
            >
              {statusMessage()}
            </Text>
          ) : null}
          {scultaStatus()?.code ? (
            <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-mcp-code">{scultaStatus()?.code ?? ""}</Text>
          ) : null}
        </View>
        <TonePanel tone="info" icon="Shield" label="sculta-gpl-notice">
          <View class="gap-2">
            <Text class="text-xs text-foreground">{t("sculta.installer.gplNotice")}</Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Tip tip={fullTip(SCULTA_SOURCE_URL)}>
                <ActionButton
                  small
                  icon="ExternalLink"
                  label={t("sculta.installer.sources")}
                  accessibilityLabel="sculta-sources"
                  onPress={openScultaSource}
                />
              </Tip>
            </View>
          </View>
        </TonePanel>
      </View>
    </SectionCard>
  );
}

export function Assets() {
  untracked(checkAssetsEnginesOnOpen);
  const tab = signal<"local" | "paid">("local");
  return (
    <View class="gap-5" accessibilityLabel="section-assets">
      <SegmentedTabs
        value={tab()}
        onChange={(next) => tab.set(next as "local" | "paid")}
        options={[
          { value: "local", label: t("pipeline.localEngines") },
          { value: "paid", label: t("assets.tab.paid") },
        ]}
      />
      {tab() === "local" ? (
        <View class="gap-5" accessibilityLabel="assets-tab-local">
          <SectionCard title={t("assets.gpu")} icon="cpu" info={t("ux.hint.gpuIdle")}>
            <GpuMemory />
          </SectionCard>
          <SectionCard title={t("pipeline.localEngines")} icon="boxes">
            {ENGINES.map((e) => (
              <EngineRow engine={e} />
            ))}
          </SectionCard>
          <ScultaCard showOverride />
          <CollapsibleSection
            title={t("assets.workflows")}
            icon="boxes"
            info={t("assets.workflowsInfo")}
            label="assets-workflows-advanced"
            triggerLabel="assets-workflows-toggle"
            contentClass="border-t border-border/60"
          >
            <Workflows />
          </CollapsibleSection>
        </View>
      ) : null}
      {tab() === "paid" ? (
        <View class="gap-5" accessibilityLabel="assets-tab-paid">
          <SectionCard title={t("assets.title")} icon="shield">
            {PROVIDERS.map(([slot, name], i) => (
              <View class="border-b border-border/60 last:border-b-0">
                <SecretRow slot={slot} label={name} top={i > 0} />
                <View class="flex-row flex-wrap items-center justify-between gap-2 px-4 pb-2.5">
                  <Text class="text-xs text-muted-foreground">{t("assets.keyHint")}</Text>
                  <Tip tip={fullTip(ASSET_KEY_URLS[slot] ?? "")}>
                    <ActionButton
                      small
                      icon="ExternalLink"
                      label={`${name} · ${t("assets.getKey")}`}
                      accessibilityLabel={`asset-get-key-${slot}`}
                      onPress={() => openAssetKeyUrl(ASSET_KEY_URLS[slot])}
                    />
                  </Tip>
                </View>
                {slot === "fal" ? (
                  <View class="flex-row flex-wrap items-center justify-between gap-2 border-t border-border/60 px-4 py-2.5" accessibilityLabel="assets-fal-models-note">
                    <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{t("assets.falModelsNote")}</Text>
                    <Tip tip={fullTip(FAL_MODELS_URL)}>
                      <ActionButton
                        small
                        icon="ExternalLink"
                        label={t("assets.viewModels")}
                        accessibilityLabel="asset-fal-models-link"
                        onPress={() => openAssetKeyUrl(FAL_MODELS_URL)}
                      />
                    </Tip>
                  </View>
                ) : null}
              </View>
            ))}
          </SectionCard>
        </View>
      ) : null}
    </View>
  );
}

// ---- Plugins ----------------------------------------------------------------------------------
//
// Settings → Plugins (plugin-engine P6): the legacy `PluginsPanel.tsx:172-546` over the host's
// `plugins.*` posts. `plugins.ts` owns the state and the one flight per `op:id`; this page draws it.
// A post that changed the store makes the shell send the `plugins` event, which reads the list
// again, so a card never shows a version the store no longer has.
//
// What the host answers for is what is drawn. An installed entry carries counts (tools, prompts,
// hooks, settings), the panel's title, the configuration-server flag, the declared capabilities and
// the manifest's catalog (`settingFields`, `promptEntries`); the tools are named by a live handshake
// (`plugins.test`), never by the manifest list. The folder is typed or picked from the system's
// dialog (`ada.fs.pickFile {directory: true}`), which is the legacy's `plugins.pick`. The card's
// configuration form (P6b2) reads `plugins.config {id}` and saves it in one patch, offered beside
// the panel action as the legacy offered both; the plugin's own server window is P7.

/** A log block with no line says so, as the legacy `<pre>` did. */
const EMPTY_LOGS = "—";

/** The mark of each kind, the legacy `kindGlyph` map; an unknown kind is the puzzle. */
const KIND_MARK: Partial<Record<string, MarkName>> = {
  mcp: "puzzle",
  "prompt-pack": "book",
  hooks: "webhook",
  panel: "panel",
  provider: "cloud",
};

const kindMark = (kind: string): MarkName => KIND_MARK[kind] ?? "puzzle";

/** The four stats of the legacy page: installed, enabled, the tools and the prompts of the list. */
function PluginStats() {
  const sum = (pick: (plugin: InstalledPlugin) => number): number => pluginList().reduce((total, plugin) => total + pick(plugin), 0);
  return (
    <View class="flex-row flex-wrap gap-2" accessibilityLabel="plugin-stats">
      <Stat label={t("plugins.stats.installed")} value={String(pluginList().length)} measure="plugins:installed" />
      <Stat label={t("plugins.stats.active")} value={String(pluginList().filter((plugin) => plugin.enabled).length)} measure="plugins:active" />
      <Stat label={t("plugins.stats.tools")} value={String(sum((plugin) => plugin.tools))} measure="plugins:tools" />
      <Stat label={t("plugins.stats.prompts")} value={String(sum((plugin) => plugin.prompts))} measure="plugins:prompts" />
    </View>
  );
}

/** One registry entry: what the index lists, and the one action it allows (install or update). */
function RegistryRow(props: { entry: RegistryEntry }) {
  // The search's answer replaces the rows; this reads the newest entry with the same id.
  const entry = (): RegistryEntry => registryEntries()?.find((row) => row.id === props.entry.id) ?? props.entry;
  const busy = (): boolean => pluginBusy(flightKey(entry().installed ? "update" : "install.registry", entry().id));
  // The index already lists this exact version: there is nothing to do for it, as in the legacy.
  const current = (): boolean => entry().installed && (entry().installedVersion ?? "") === entry().version;
  return (
    <View class={`min-w-0 flex-row flex-wrap items-center gap-2 bg-background/40 px-2.5 py-2 ${round("card")}`} accessibilityLabel={`registry-entry ${entry().id}`}>
      <Text class="text-sm font-medium text-foreground">{entry().name}</Text>
      <Badge text={entry().id} label={`registry-id ${entry().id}`} />
      <Text class="text-xs text-muted-foreground">{`v${entry().version}`}</Text>
      <Badge text={entry().signed ? t("plugins.signed") : t("plugins.unsigned")} tone={entry().signed ? "success" : "warning"} />
      {entry().installed ? <Badge text={fmt(t("plugins.installed"), { version: entry().installedVersion ?? "" })} tone="primary" /> : null}
      <View class="ms-auto">
        <ActionButton
          small
          icon={entry().installed ? "RefreshCw" : "Download"}
          label={entry().installed ? t("plugins.update") : t("plugins.install")}
          accessibilityLabel={`${entry().installed ? t("plugins.update") : t("plugins.install")} ${entry().id}`}
          disabled={busy() || current()}
          onPress={() => installFromRegistry(entry())}
        />
      </View>
    </View>
  );
}

/** What a search found: the entries, or that nothing matched. Absent until a search ran. */
function RegistryResults() {
  const entries = registryEntries();
  if (entries === null) return null;
  if (entries.length === 0) {
    return (
      <Text class="text-xs text-muted-foreground" accessibilityLabel="plugin-registry-empty">
        {t("plugins.noResults")}
      </Text>
    );
  }
  return (
    <View class="gap-1.5" accessibilityLabel="plugin-registry-results">
      {entries.map((entry) => (
        <RegistryRow entry={entry} />
      ))}
    </View>
  );
}

/** Install remotely: the two settings the host reads, the search and its answer, folded away. */
function Registry() {
  const open = (): boolean => registryOpen();
  return (
    <View class="px-4 py-3">
      <Collapsible
        open={open()}
        reveal
        class={`bg-background/30 ${round("control")}`}
        content={
          <View class="gap-3 border-t border-border/50 p-3" accessibilityLabel="plugin-registry">
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("plugins.registryUrl")}</Text>
              <CommitField
                label={t("plugins.registryUrl")}
                value={settingStr("pluginRegistryUrl")}
                width="w-full max-w-md"
                placeholder="https://github.com/<owner>/<repo>/raw/main/index.json"
                validate={urlProblem}
                onCommit={(pluginRegistryUrl) => saveSettings({ pluginRegistryUrl })}
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("plugins.registryKey")}</Text>
              <CommitField
                label={t("plugins.registryKey")}
                value={settingStr("pluginTrustedKey")}
                width="w-full max-w-md"
                onCommit={(pluginTrustedKey) => saveSettings({ pluginTrustedKey })}
              />
            </View>
            <View class="flex-row flex-wrap items-center gap-2">
              <Input
                accessibilityLabel={t("plugins.registrySearch")}
                value={registryQuery()}
                placeholder={t("plugins.registrySearch")}
                onChange={(e) => registryQuery.set(e.value)}
                onSubmit={() => searchRegistry()}
                submitBehavior="submit"
                class={`h-8 min-w-36 flex-1 border border-input bg-background px-2 text-xs text-foreground focus:border-ring ${round("control")}`}
              />
              <ActionButton small icon="Search" label={t("plugins.search")} disabled={pluginBusy(flightKey("registry.search"))} onPress={searchRegistry} />
            </View>
            <RegistryResults />
          </View>
        }
      >
        <View class="flex-row items-center gap-1.5 p-2">
          <Button
            accessibilityLabel={t("plugins.registry")}
            selected={open()}
            onPress={() => registryOpen.set(!open())}
            class={`min-w-0 flex-1 flex-row items-center gap-1.5 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="text-xs font-medium text-foreground">{t("plugins.registry")}</Text>
          </Button>
          <InfoHint label={t("plugins.registry")} text={t("plugins.registryHint")} />
        </View>
      </Collapsible>
    </View>
  );
}

// ---- Plugin configuration (P6b2) --------------------------------------------------------------
//
// The legacy `PluginConfigPanel.tsx:19-229` over the host's `plugins.config`: the manifest's setting
// fields by group (the legacy order; an unknown group is drawn with the last one), the six types,
// the prompt blocks by file with their custom instructions, and the capability grants. The catalog
// comes from `plugins.list` (`settingFields`, `promptEntries`); opening posts `plugins.config {id}`
// and its `result.config` is the only source of values. Secrets arrive as `{set, hint}`, never their
// value, and a typed secret only travels in the save that follows.
//
// One Save for the whole form, as the legacy has: a control edits a draft, and the save posts every
// draft as one patch (`values`, `disabledPrompts`, `customPrompt`, `grants` and the typed secrets).
// Clearing a secret is the one action of its own, as the legacy's `clearSecret` was: it posts that
// single secret as `null`. One flight per plugin; a second save while one is in the air is dropped.

/** The legacy `GROUPS`, in the order the groups are drawn. */
const CONFIG_GROUPS = ["general", "assemblyline", "cape", "victim", "analysis", "connectors", "orchestrator", "keys", "panel", "advanced"] as const;

/** A setting as the form holds it. `null` is a cleared number, which the patch leaves out. */
type ConfigScalar = string | number | boolean;

/** The group one field belongs to; a group this build does not know is `advanced`. */
const configGroup = (field: PluginSettingField): string =>
  (CONFIG_GROUPS as readonly string[]).includes(field.group) ? field.group : "advanced";

/**
 * Whether an option's `when` holds: the field it names reads `equals`. Both sides compare as text,
 * so a switch (`true`) or a number (`4`) gates an option exactly as a word does (the legacy compared
 * them strictly, which never matched a switch).
 */
const whenHolds = (when: PluginSettingWhen | undefined, values: Record<string, unknown>): boolean =>
  when === undefined || String(values[when.field] ?? "") === when.equals;

/** The choices a select offers now: an option whose `when` does not hold is not offered. */
const offeredOptions = (field: PluginSettingField, values: Record<string, unknown>): PluginSettingOption[] =>
  (field.options ?? []).filter((option) => whenHolds(option.when, values));

const asScalar = (value: unknown): ConfigScalar | undefined =>
  typeof value === "string" || typeof value === "number" || typeof value === "boolean" ? value : undefined;

/** The field's value with the manifest's default behind it, as the legacy resolved it. */
const configValue = (field: PluginSettingField, values: Record<string, unknown>): ConfigScalar =>
  asScalar(values[field.id]) ?? asScalar(field.default) ?? (field.type === "boolean" ? false : "");

const FIELD_INPUT = `h-8 w-64 min-w-0 max-w-full border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`;
const FIELD_AREA = `min-h-16 w-full border border-border/80 bg-input px-3 py-2 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`;
const FIELD_POPUP = () => selectPopup();
const FIELD_ITEM = () => selectItem();

/** The configuration of one plugin, as the card draws it while its Config action is on. */
function PluginConfigEditor(props: { plugin: InstalledPlugin }) {
  const id = (): string => props.plugin.id;
  const state = (): { view: PluginConfigView | null; error: string | null } => pluginConfigs()[id()] ?? { view: null, error: null };
  const view = (): PluginConfigView | null => state().view;
  const failure = (): string | null => state().error;
  const busy = (): boolean => pluginBusy(flightKey("config", id()));
  const status = (): "saving" | "saved" | undefined => pluginConfigStatus()[id()];
  // The drafts on screen. A new answer (the first read, a save, a reopen) replaces them; a repaint of
  // the page does not, so nothing typed is lost while the list refreshes.
  const values = signal<Record<string, unknown>>({});
  const secretDrafts = signal<Record<string, string>>({});
  const disabledPrompts = signal<string[]>([]);
  const custom = signal("");
  const grants = signal<Record<string, boolean>>({});
  let applied: PluginConfigView | null = null;
  effect(() => {
    const next = view();
    if (next === null) {
      // A form that mounted after its card opened, or whose read was refused, asks once more.
      if (failure() === null) untracked(() => requestPluginConfig(id()));
      return;
    }
    if (next === applied) return;
    applied = next;
    values.set({ ...next.values });
    secretDrafts.set({});
    disabledPrompts.set([...next.disabledPrompts]);
    custom.set(next.customPrompt);
    grants.set({ ...next.grants });
  });
  const fields = (): PluginSettingField[] => props.plugin.settingFields ?? [];
  const prompts = (): PromptEntry[] => props.plugin.promptEntries ?? [];
  const groups = (): { group: string; fields: PluginSettingField[] }[] => {
    const byGroup = new Map<string, PluginSettingField[]>();
    for (const field of fields()) {
      const group = configGroup(field);
      const held = byGroup.get(group);
      if (held === undefined) byGroup.set(group, [field]);
      else held.push(field);
    }
    return CONFIG_GROUPS.filter((group) => byGroup.has(group)).map((group) => ({ group, fields: byGroup.get(group) ?? [] }));
  };
  /** One edit; changing a select moves each dependent select to its first option the new value allows. */
  const setValue = (field: PluginSettingField, value: ConfigScalar | null): void => {
    const next: Record<string, unknown> = { ...values(), [field.id]: value };
    if (field.type === "select" && value !== null) {
      for (const dependent of fields()) {
        if (dependent.type !== "select" || dependent.id === field.id) continue;
        if (!(dependent.options ?? []).some((option) => option.when?.field === field.id)) continue;
        const first = offeredOptions(dependent, next)[0];
        if (first !== undefined) next[dependent.id] = first.value;
      }
    }
    values.set(next);
  };
  const save = (): void => {
    if (busy() || view() === null) return;
    const patch: PluginConfigPatch = {
      values: Object.fromEntries(Object.entries(values()).filter(([, value]) => asScalar(value) !== undefined)),
      disabledPrompts: disabledPrompts(),
      customPrompt: custom(),
      grants: grants(),
    };
    const filled = Object.entries(secretDrafts()).filter(([, text]) => text !== "");
    if (filled.length > 0) patch.secrets = Object.fromEntries(filled);
    savePluginConfig(id(), patch);
  };
  const promptKey = (entry: PromptEntry): string => `${id()}:${entry.file}`;
  const promptOn = (entry: PromptEntry): boolean => !disabledPrompts().includes(promptKey(entry));
  const togglePrompt = (entry: PromptEntry, on: boolean): void =>
    disabledPrompts.set(on ? disabledPrompts().filter((key) => key !== promptKey(entry)) : [...disabledPrompts(), promptKey(entry)]);
  /** The grants the legacy offered, and whether this plugin declares anything that makes one matter. */
  const grantRows = (): { key: string; label: string; relevant: boolean }[] => [
    { key: "network", label: t("plugins.config.network"), relevant: (props.plugin.capabilities.network?.length ?? 0) > 0 },
    { key: "env", label: t("plugins.config.env"), relevant: (props.plugin.capabilities.env?.length ?? 0) > 0 },
    { key: "secrets", label: t("plugins.config.secrets"), relevant: fields().some((field) => field.type === "secret") },
    { key: "filesystem.read", label: t("plugins.config.read"), relevant: (props.plugin.capabilities.filesystem?.read?.length ?? 0) > 0 },
    { key: "filesystem.write", label: t("plugins.config.write"), relevant: (props.plugin.capabilities.filesystem?.write?.length ?? 0) > 0 },
  ];
  const drawSecret = (field: PluginSettingField): JSX.Element => {
    const stored = (): PluginConfigSecret | undefined => view()?.secrets[field.id];
    const configured = (): boolean => stored()?.set === true;
    const hint = (): string => stored()?.hint ?? "";
    return (
      <Row label={field.label} help={field.description}>
        <View class="min-w-0 flex-col items-end gap-1">
          <View class="min-w-0 flex-row flex-wrap items-center gap-2">
            <Input
              accessibilityLabel={field.label}
              masked
              autoCorrect={false}
              autoCapitalize="none"
              value={secretDrafts()[field.id] ?? ""}
              placeholder={configured() ? `${t("plugins.config.savedHint")} ${hint()}`.trim() : t("plugins.config.notSet")}
              onChange={(e) => secretDrafts.set({ ...secretDrafts(), [field.id]: e.value })}
              class={FIELD_INPUT}
            />
            {!configured() ? null : (
              <ActionButton
                small
                icon="Trash2"
                label={t("plugins.config.clear")}
                accessibilityLabel={`${t("plugins.config.clear")} ${field.label}`}
                disabled={busy()}
                onPress={() => clearPluginSecret(id(), field.id)}
              />
            )}
          </View>
          {!configured() ? null : (
            <Text class="text-xs text-muted-foreground" accessibilityLabel={`plugin-secret ${field.id}`}>
              {`${t("plugins.config.set")} ${hint()}`.trim()}
            </Text>
          )}
        </View>
      </Row>
    );
  };
  const drawField = (field: PluginSettingField): JSX.Element => {
    if (field.type === "boolean") {
      return <SwitchRow label={field.label} help={field.description} checked={configValue(field, values()) === true} onChange={(checked) => setValue(field, checked)} />;
    }
    if (field.type === "select") {
      const value = configValue(field, values());
      const chosen = String(value);
      const options = offeredOptions(field, values());
      const title = (): string => options.find((option) => option.value === chosen)?.label ?? chosen;
      return (
        <Row label={field.label} help={field.description}>
          <View class="w-64 max-w-full shrink-0 min-w-0">
            {options.length > 8 ? (
              <SearchableSelect
                compact
                label={field.label}
                value={chosen}
                options={options}
                disabled={options.length === 0}
                onChange={(next) => setValue(field, next)}
              />
            ) : (
              <Select
                accessibilityLabel={field.label}
                value={chosen}
                items={options.map((option) => ({ value: option.value, title: option.label }))}
                disabled={options.length === 0}
                onChange={(event) => {
                  if (event.value !== null) setValue(field, event.value);
                }}
                popupClass={FIELD_POPUP()}
                itemClass={FIELD_ITEM()}
                trigger={<SelectTrigger compact textClass="text-sm" value={title()} disabled={options.length === 0} />}
              />
            )}
          </View>
        </Row>
      );
    }
    if (field.type === "number") {
      const value = configValue(field, values());
      return (
        <Row label={field.label} help={field.description}>
          <NumberStepField
            accessibilityLabel={field.label}
            value={typeof value === "number" && Number.isFinite(value) ? value : null}
            min={field.min ?? undefined}
            max={field.max ?? undefined}
            step={1}
            widthClass="w-36"
            onChange={(next) => setValue(field, next)}
          />
        </Row>
      );
    }
    if (field.type === "secret") return drawSecret(field);
    if (field.type === "textarea") {
      return (
        <Row label={field.label} help={field.description} stacked>
          <Input
            accessibilityLabel={field.label}
            multiline
            value={String(configValue(field, values()))}
            onChange={(e) => setValue(field, e.value)}
            class={FIELD_AREA}
          />
        </Row>
      );
    }
    // `text`, and any type a newer manifest may add: a single line of text.
    return (
      <Row label={field.label} help={field.description}>
        <Input accessibilityLabel={field.label} value={String(configValue(field, values()))} onChange={(e) => setValue(field, e.value)} class={FIELD_INPUT} />
      </Row>
    );
  };
  return (
    <View class="gap-3 border-t border-border/60 px-4 pb-3 pt-3" accessibilityLabel={`plugin-config ${id()}`}>
      <View class="flex-row flex-wrap items-center gap-2">
        <Text class="min-w-0 flex-1 text-sm font-semibold text-foreground">{t("plugins.config.title")}</Text>
        {status() === "saving" ? <Text class="text-xs text-muted-foreground">{t("plugins.config.saving")}</Text> : null}
        {status() === "saved" ? <Text class="text-xs text-muted-foreground">{t("plugins.config.saved")}</Text> : null}
        <ActionButton
          small
          primary
          icon="Save"
          label={t("plugins.config.save")}
          accessibilityLabel={`${t("plugins.config.save")} ${id()}`}
          disabled={busy() || view() === null}
          onPress={save}
        />
      </View>
      {failure() === null ? null : (
        <TonePanel tone="destructive" icon="TriangleAlert" label={`plugin-config-error ${id()}`}>
          <Text class="text-xs text-foreground">{failure() ?? ""}</Text>
        </TonePanel>
      )}
      {view() === null ? null : (
        <>
          {groups().map((group) => (
            <View class="gap-1" accessibilityLabel={`plugin-config-group ${group.group}`}>
              <Text class="px-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t(`plugins.config.group.${group.group}`)}</Text>
              <View class={`min-w-0 overflow-hidden bg-background/30 ${round("control")}`}>{group.fields.map(drawField)}</View>
            </View>
          ))}
          {prompts().length === 0 ? null : (
            <View class="gap-1" accessibilityLabel={`plugin-prompts ${id()}`}>
              <Text class="px-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("plugins.config.prompts")}</Text>
              <View class={`min-w-0 overflow-hidden bg-background/30 ${round("control")}`}>
                {prompts().map((entry) => (
                  <SwitchRow
                    label={entry.name ?? entry.file}
                    help={entry.description ?? `${entry.file} · ${entry.kind}`}
                    checked={promptOn(entry)}
                    onChange={(on) => togglePrompt(entry, on)}
                  />
                ))}
                <Row label={t("plugins.config.custom")} help={t("plugins.config.customHint")} stacked>
                  <Input accessibilityLabel={t("plugins.config.custom")} multiline value={custom()} onChange={(e) => custom.set(e.value)} class={FIELD_AREA} />
                </Row>
              </View>
            </View>
          )}
          {!grantRows().some((row) => row.relevant) ? null : (
            <View class="gap-1" accessibilityLabel={`plugin-grants ${id()}`}>
              <Text class="px-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("plugins.config.permissions")}</Text>
              <View class={`min-w-0 overflow-hidden bg-background/30 ${round("control")}`}>
                {grantRows()
                  .filter((row) => row.relevant)
                  .map((row) => (
                    <SwitchRow label={row.label} checked={grants()[row.key] ?? true} onChange={(checked) => grants.set({ ...grants(), [row.key]: checked })} />
                  ))}
              </View>
            </View>
          )}
        </>
      )}
    </View>
  );
}

/** One installed plugin: its marks, its switch, what it declares, its details, its actions and its logs. */
function PluginCard(props: { plugin: InstalledPlugin }) {
  // A post answers with the changed plugin and the list is read again: the card always draws the
  // row the list holds now, never the copy it was created with.
  const plugin = (): InstalledPlugin => pluginList().find((row) => row.id === props.plugin.id) ?? props.plugin;
  const key = (op: string): string => flightKey(op, plugin().id);
  const running = (): boolean => pluginUsage()[plugin().id]?.running === true;
  // The services the manifest declares, measured by `plugins.usage`; an empty list draws nothing.
  const services = (): PluginServiceUsage[] => pluginUsage()[plugin().id]?.services ?? [];
  const details = (): boolean => pluginDetails()[plugin().id] === true;
  const update = (): PluginUpdateState | undefined => pluginUpdates()[plugin().id];
  // The last update's own answer: a GitHub release is not signed, and its page is shown with it.
  const outcome = (): PluginUpdateOutcome | undefined => pluginUpdateOutcomes()[plugin().id];
  const hasLogs = (): boolean => pluginLogs()?.id === plugin().id;
  const logs = (): string[] => (hasLogs() ? (pluginLogs()?.lines ?? []) : []);
  const caps = (): string[] => capabilityLines(plugin());
  const summaryRow = (): PluginSummary | undefined => (snapshot().plugins ?? []).find((row) => row.id === plugin().id);
  const promptPacks = () => summaryRow()?.promptPacks ?? [];
  const hooksList = (): PluginHookInfo[] =>
    Array.isArray(summaryRow()?.hooks) ? (summaryRow()!.hooks as PluginHookInfo[]) : [];
  const providerAdapters = () => summaryRow()?.providerAdapters ?? [];
  const specialistMounts = () => summaryRow()?.specialistMounts ?? [];
  const usePluginProvider = () => {
    const adapter = providerAdapters()[0];
    if (!adapter) {
      pluginError.set(t("plugins.adapterMissing"));
      return;
    }
    saveSettings({
      provider: "custom",
      baseUrl: adapter.baseUrl,
      model: adapter.models?.[0] ?? adapter.model ?? "",
    });
    pluginNotice.set(fmt(t("plugin.notice.provider"), { label: adapter.label, url: adapter.baseUrl }));
  };
  const features = (): string[] => {
    const row = plugin();
    return [
      row.tools > 0 ? `${row.tools} ${t("plugins.tools")}` : "",
      row.prompts > 0 ? fmt(t("plugins.promptsCount"), { n: row.prompts }) : "",
      row.hooks > 0 ? fmt(t("plugins.hooksCount"), { n: row.hooks }) : "",
      row.panel === undefined ? "" : `${t("plugins.panelLabel")}: ${row.panel.title}`,
      row.server ? t("plugins.server") : "",
      row.settings > 0 ? fmt(t("plugins.settingsCount"), { n: row.settings }) : "",
      ...(row.boosts ?? []).map((b) => `${t("plugins.boostsLabel")}: ${b}`),
      ...(row.targets ?? []).map((tg) => `${t("plugins.targetsLabel")}: ${tg}`),
    ].filter((text) => text !== "");
  };
  const summary = (): string =>
    [plugin().tools > 0 ? `${plugin().tools} ${t("plugins.tools")}` : "", caps().length > 0 ? `${caps().length} ${t("plugins.permissions").toLowerCase()}` : ""]
      .filter((text) => text !== "")
      .join(" · ");
  const hasDetails = (): boolean =>
    caps().length > 0 ||
    plugin().panel !== undefined ||
    plugin().settingsPage !== undefined ||
    promptPacks().length > 0 ||
    hooksList().length > 0 ||
    providerAdapters().length > 0 ||
    specialistMounts().length > 0;
  // The configuration form is only offered when there is something to configure: fields, prompt
  // blocks or a declared capability (which is what the grants act on).
  const configOffered = (): boolean => (plugin().settingFields?.length ?? 0) > 0 || (plugin().promptEntries?.length ?? 0) > 0 || caps().length > 0;
  const configOpen = (): boolean => pluginConfigOpen()[plugin().id] === true;
  // A plugin with a configuration server opens its page, as the legacy did: the label is the page's
  // own title, else the action's key. A plugin without one keeps the embedded configuration form.
  const serverLabel = (): string => plugin().settingsPage?.title ?? t("plugins.config.title");
  const serverError = (): string => pluginServerErrors()[plugin().id] ?? "";
  return (
    <SectionCard title={plugin().name} icon={kindMark(plugin().kind)} info={plugin().description}>
      <View class="flex-row flex-wrap items-center gap-1 px-4 pt-3" accessibilityLabel={`plugin-marks ${plugin().id}`}>
        <Badge text={plugin().id} label={`plugin-id ${plugin().id}`} />
        <Text class="text-xs text-muted-foreground">{`v${plugin().version}`}</Text>
        <Badge text={plugin().kind} tone="primary" />
        <Badge text={plugin().signed ? t("plugins.signed") : t("plugins.unsigned")} tone={plugin().signed ? "success" : "warning"} />
        {running() ? <Badge text={t("plugins.running")} tone="success" /> : null}
      </View>
      <SwitchRow label={t("plugins.enabled")} checked={plugin().enabled} onChange={(enabled) => togglePlugin(plugin(), enabled)} />
      {plugin().surfaces.length === 0 && features().length === 0 ? null : (
        <View class="flex-row flex-wrap items-center gap-1 px-4 py-2" accessibilityLabel={`plugin-features ${plugin().id}`}>
          {plugin().surfaces.map((surface) => (
            <Badge text={surface} tone="primary" />
          ))}
          {features().map((text) => (
            <Badge text={text} />
          ))}
        </View>
      )}
      {services().length === 0 ? null : (
        <View class="gap-0.5 px-4 pb-2" accessibilityLabel={`plugin-services ${plugin().id}`}>
          {services().map((service) => (
            <View class="gap-0.5" accessibilityLabel={`plugin-service ${service.id}`}>
              <View class="flex-row items-center gap-1.5">
                <View class="size-1.5 shrink-0 rounded-full" style={{ backgroundColor: service.running ? token("success") : token("border") }} />
                <Text class="min-w-0 truncate text-xs text-muted-foreground">{service.label}</Text>
                <Text class="ms-auto whitespace-nowrap text-xs tabular-nums text-muted-foreground">
                  {service.running ? `${service.count} · ${t("plugins.running")}` : String(service.count)}
                </Text>
              </View>
              {service.reason === undefined ? null : (
                <Text class="ps-3 text-xs text-warning" accessibilityLabel={`plugin-service-reason ${service.id}`}>
                  {service.reason}
                </Text>
              )}
            </View>
          ))}
        </View>
      )}
      {plugin().hooks > 0 ? (
        <Text class="px-4 pb-2 text-xs text-warning" accessibilityLabel={`plugin-hooks-warning ${plugin().id}`}>
          {t("plugins.hooksWarning")}
        </Text>
      ) : null}
      {!hasDetails() ? null : (
        <Collapsible
          open={details()}
          reveal
          class={`mx-4 mb-2 bg-background/30 ${round("control")}`}
          content={
            <View class="border-t border-border/50" accessibilityLabel={`plugin-details ${plugin().id}`}>
              {plugin().panel === undefined ? null : <Fact label={t("plugins.panelLabel")} value={plugin().panel?.title ?? ""} />}
              {plugin().settingsPage === undefined ? null : <Fact label={t("plugins.config.title")} value={plugin().settingsPage?.title ?? ""} />}
              {caps().length === 0 ? null : <Fact label={t("plugins.permissions")} value={caps().join(" · ")} mono />}
              {promptPacks().length === 0 ? null : (
                <Fact
                  label={t("plugins.config.prompts")}
                  value={promptPacks().map((p) => p.name ?? p.file ?? p.goal ?? p.id ?? "").filter(Boolean).join(" · ")}
                />
              )}
              {hooksList().length === 0 ? null : (
                <Fact
                  label={fmt(t("plugins.hooksCount"), { n: hooksList().length })}
                  value={hooksList().map((h) => [h.phase, h.event, h.tool].filter(Boolean).join(":")).filter(Boolean).join(" · ")}
                  mono
                />
              )}
              {providerAdapters().length === 0 ? null : (
                <Fact
                  label={t("plugins.providerLabel")}
                  value={providerAdapters().map((a) => `${a.label} (${a.baseUrl})`).join(" · ")}
                  mono
                />
              )}
              {specialistMounts().length === 0 ? null : (
                <Fact
                  label={t("setup.specialist")}
                  value={specialistMounts().map((m) => [m.runtime, m.label ?? m.path].filter(Boolean).join(" · ")).join(", ")}
                />
              )}
            </View>
          }
        >
          <Button
            accessibilityLabel={`${t("plugins.details")} ${plugin().id}`}
            selected={details()}
            onPress={() => togglePluginDetails(plugin().id)}
            class={`w-full flex-row items-center gap-1.5 px-2 py-1.5 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Glyph name={details() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("plugins.details")}</Text>
            <Text class="ms-auto text-xs text-muted-foreground">{summary()}</Text>
          </Button>
        </Collapsible>
      )}
      <View class="flex-row flex-wrap items-center gap-2 border-t border-border/60 px-4 py-3" accessibilityLabel={`plugin-actions ${plugin().id}`}>
        <ActionButton
          small
          icon="Play"
          label={t("plugins.test")}
          accessibilityLabel={`${t("plugins.test")} ${plugin().id}`}
          disabled={!plugin().enabled || pluginBusy(key("test"))}
          onPress={() => runPluginTest(plugin())}
        />
        {update()?.status === "available" ? (
          <ActionButton
            small
            primary
            icon="Download"
            label={`${t("plugins.update")} ${update()?.latest ?? ""}`.trim()}
            accessibilityLabel={`${t("plugins.update")} ${plugin().id}`}
            disabled={pluginBusy(key("update"))}
            onPress={() => applyPluginUpdate(plugin())}
          />
        ) : (
          <ActionButton
            small
            icon="RefreshCw"
            label={t("plugins.checkUpdates")}
            accessibilityLabel={`${t("plugins.checkUpdates")} ${plugin().id}`}
            disabled={pluginBusy(key("update.check"))}
            onPress={() => checkPluginUpdate(plugin())}
          />
        )}
        {update()?.status === "available" ? (
          <View class="flex-row items-center gap-1">
            <Badge
              text={`${t("update.status.available")} ${update()?.latest ?? ""}`.trim()}
              tone="primary"
              icon="Download"
              label={`plugin-update-available ${plugin().id}`}
            />
            {update()?.pageUrl === undefined ? null : <InfoHint label={t("update.status.available")} text={update()?.pageUrl} />}
          </View>
        ) : null}
        {update()?.status === "latest" ? <Badge text={t("update.status.latest")} tone="success" icon="Check" /> : null}
        {update()?.status === "error" ? (
          <View class="flex-row items-center gap-1">
            <Badge text={t("update.status.error")} tone="bad" />
            <InfoHint label={t("update.status.error")} text={update()?.error} />
          </View>
        ) : null}
        {update()?.status === "unavailable" ? <Badge text={t("update.status.unavailable")} label={`plugin-update-unavailable ${plugin().id}`} /> : null}
        {plugin().panel === undefined ? null : (
          <ActionButton small icon="PanelTop" label={t("plugins.openPanel")} accessibilityLabel={`${t("plugins.openPanel")} ${plugin().id}`} onPress={() => openPluginPanel(plugin())} />
        )}
        {plugin().kind === "provider" || providerAdapters().length > 0 ? (
          <ActionButton
            small
            icon="Network"
            label={t("plugins.useProvider")}
            accessibilityLabel={`plugin-use-provider ${plugin().id}`}
            onPress={usePluginProvider}
          />
        ) : null}
        {plugin().server ? (
          <ActionButton
            small
            icon="Settings2"
            label={serverLabel()}
            accessibilityLabel={`${serverLabel()} ${plugin().id}`}
            disabled={!plugin().enabled || pluginBusy(flightKey("server.start", plugin().id))}
            onPress={() => startPluginServer(plugin())}
          />
        ) : !configOffered() ? null : (
          <ActionButton
            small
            icon="Settings2"
            label={t("plugins.config.title")}
            accessibilityLabel={`${t("plugins.config.title")} ${plugin().id}`}
            onPress={() => openPluginConfig(plugin())}
          />
        )}
        <ActionButton
          small
          icon="ScrollText"
          label={t("plugins.logs")}
          accessibilityLabel={`${t("plugins.logs")} ${plugin().id}`}
          disabled={pluginBusy(key("logs"))}
          onPress={() => showPluginLogs(plugin())}
        />
        <View class="ms-auto">
          <ActionButton
            small
            destructive
            icon="Trash2"
            label={t("plugins.remove")}
            accessibilityLabel={`${t("plugins.remove")} ${plugin().id}`}
            disabled={pluginBusy(key("remove"))}
            onPress={() => askRemovePlugin(plugin())}
          />
        </View>
      </View>
      {outcome()?.source !== "github" ? null : (
        <View class="px-4 pb-3" accessibilityLabel={`plugin-update-unsigned ${plugin().id}`}>
          <TonePanel tone="warning" icon="TriangleAlert">
            <Text class="text-sm text-foreground">{t("plugins.unsigned")}</Text>
            {outcome()?.url === undefined ? null : <Text class="font-mono text-xs text-muted-foreground">{outcome()?.url}</Text>}
          </TonePanel>
        </View>
      )}
      {serverError() === "" ? null : (
        <View class="px-4 pb-3">
          <TonePanel tone="destructive" icon="TriangleAlert" label={`plugin-server-error ${plugin().id}`}>
            <Text class="text-sm text-foreground">{serverError()}</Text>
          </TonePanel>
        </View>
      )}
      {!hasLogs() ? null : (
        <View class="px-4 pb-3">
          <Scroll class={`max-h-48 min-w-0 bg-background p-2 ${round("control")}`} accessibilityLabel={`plugin-logs ${plugin().id}`}>
            <Text class="font-mono text-xs text-muted-foreground">{logs().length > 0 ? logs().join("\n") : EMPTY_LOGS}</Text>
          </Scroll>
        </View>
      )}
      {plugin().server || !configOpen() || !configOffered() ? null : <PluginConfigEditor plugin={plugin()} />}
    </SectionCard>
  );
}

/** The two confirmations the legacy asked for: turning a plugin with hooks on, and removing one. */
function PluginConfirmDialog() {
  const pending = pluginConfirm();
  const plugin = () => pluginList().find((row) => row.id === pending?.id);
  const enabling = () => pending?.kind === "enable";
  return (
    <ConfirmDialog
      open={pending !== null}
      accessibilityLabel="plugin-confirm-dialog"
      title={enabling() ? t("plugins.enabled") : t("plugins.remove")}
      icon={enabling() ? "Check" : "Trash2"}
      subject={plugin()?.name ?? pending?.id ?? ""}
      subjectAccessibilityLabel="plugin-confirm-name"
      message={enabling() ? t("plugins.hooksWarning") : t("plugins.removeConfirm")}
      messageAccessibilityLabel="plugin-confirm-body"
      confirmLabel={enabling() ? t("plugins.enabled") : t("common.delete")}
      confirmIcon={enabling() ? "Check" : "Trash2"}
      confirmAccessibilityLabel="plugin-confirm-accept"
      cancelLabel={t("common.cancel")}
      cancelAccessibilityLabel="plugin-confirm-cancel"
      destructive={!enabling()}
      busy={pending === null ? false : pluginBusy(flightKey(enabling() ? "enable" : "remove", pending.id))}
      activeWhen={() => pluginConfirm() !== null}
      onConfirm={confirmPlugin}
      onCancel={cancelPluginConfirm}
    />
  );
}

export function Plugins() {
  openPluginsPage();
  return (
    <View class="gap-5" accessibilityLabel="section-plugins">
      <PluginStats />
      <SectionCard
        title={t("plugins.title")}
        icon="puzzle"
        action={
          <ActionButton
            small
            icon="RefreshCw"
            label={t("common.refresh")}
            accessibilityLabel={t("common.refresh")}
            disabled={pluginBusy(flightKey("list"))}
            onPress={refreshPlugins}
          />
        }
      >
        <Row label={t("plugins.folder")} help={t("plugins.folderHint")} stacked>
          <View class="w-full flex-row flex-wrap items-center gap-2">
            <Input
              accessibilityLabel={t("plugins.path")}
              value={pluginFolder()}
              placeholder={t("plugins.path")}
              onChange={(e) => pluginFolder.set(e.value)}
              onSubmit={() => installFromFolder()}
              submitBehavior="submit"
              class={`h-8 min-w-36 flex-1 border border-border/80 bg-input px-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
            />
            <ActionButton
              small
              icon="Folder"
              label={t("plugins.pick")}
              accessibilityLabel={t("plugins.pick")}
              disabled={pluginPicking()}
              onPress={pickPluginFolder}
            />
            <ActionButton
              small
              primary
              icon="Download"
              label={t("plugins.install")}
              accessibilityLabel={t("plugins.install")}
              disabled={pluginFolder().trim() === "" || pluginBusy(flightKey("install.folder"))}
              onPress={installFromFolder}
            />
          </View>
        </Row>
        <Registry />
        {!pluginListed() || pluginList().length > 0 ? null : (
          <View class="p-4">
            <EmptyState icon="Puzzle" text={t("plugins.noPlugins")} label="plugins-empty" />
          </View>
        )}
        {pluginListError() === null && pluginError() === null && pluginNotice() === null ? null : (
          <View class="gap-2 px-4 py-3">
            {pluginListError() === null ? null : <ErrorBanner text={pluginListError() ?? ""} label="plugins-list-error" compact />}
            {pluginError() === null ? null : <ErrorBanner text={pluginError() ?? ""} label="plugins-error" compact />}
            {pluginNotice() === null ? null : (
              <Text class="text-xs text-success" accessibilityLabel="plugins-notice">
                {pluginNotice() ?? ""}
              </Text>
            )}
          </View>
        )}
      </SectionCard>
      {pluginList().map((plugin) => (
        <PluginCard plugin={plugin} />
      ))}
      <CollapsibleSection
        title={t("trace.title")}
        icon="Activity"
        label="plugins-traces"
        triggerLabel="plugins-traces-toggle"
        contentClass="border-t border-border/60 p-3"
      >
        <TracePanel inset />
      </CollapsibleSection>
      <PluginConfirmDialog />
    </View>
  );
}
