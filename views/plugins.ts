// The Plugins page state (plugin-engine P6): the installed list, the registry search, the update
// checks, the configuration form, the logs and the errors, over the posts the host answers with
// `plugins.reply`.
//
// The contract (`crates/ada-app/src/plugins/page.rs`): every post carries a `rid` and is
// answered once with `plugins.reply {rid, op, ok, plugin?|plugins?|result?, error?}`. `op` is the
// suffix of the post (`list`, `install.folder`, `registry.search`, `install.registry`, `update`,
// `update.check`, `enable`, `remove`, `test`, `logs`, `usage`, `config`, `server.start`). A post
// that changed the store makes the shell send the `plugins` event afterwards (the same one the rail
// listens to); this module re-reads the installed list when it sees it, so a card never shows a
// version the store no longer has. One flight per `op:id`: a second press of the same button while
// it is in the air is dropped, not queued.
//
// The installed entry (`Installed`) carries counts and flags, not tool names; `plugins.test` is what
// names the tools a live handshake returns. It also carries the manifest's `settingFields` and
// `promptEntries`, so the configuration form (P6b2) is built from what the plugin declares:
// `plugins.config {id}` answers `result.config {values, secrets, disabledPrompts, customPrompt,
// grants}` (`secrets` as `{field: {set, hint}}`, never the value), and a `patch` of that same shape
// saves it. Saving stops the plugin's process and the host sends no list event for it, so the form
// repaints from the answer itself and the page re-reads the list and the running state.
//
// The folder button posts `ada.fs.pickFile {directory: true}` and fills the field from the
// `ada.fs.picked` answer: a cancelled dialog changes nothing and an error is shown in the page's
// banner. One dialog at a time.
import { host, signal } from "nsh";
import { fmt } from "./screens/settings/ui";
import { openPanel } from "./panels";
import { openBrowserUrl } from "./screens/panels/Browser";
import { snapshot, t } from "./store";
import type { PluginPanelSummary, PluginSummary } from "./types";

/** One capability block: declarative only, the host does not sandbox the process. */
export interface PluginCapabilities {
  filesystem?: { read?: string[]; write?: string[] };
  network?: string[];
  env?: string[];
  secrets?: string[];
}

export interface PluginSettingsPage {
  title: string;
  description?: string;
  groups: string[];
  ownPanel: boolean;
}

/** `when` of one option: it is offered only while `field` holds `equals`. Both are text. */
export interface PluginSettingWhen {
  field: string;
  equals: string;
}

/** One choice of a `select` setting. */
export interface PluginSettingOption {
  value: string;
  label: string;
  when?: PluginSettingWhen;
}

export type PluginSettingType = "text" | "textarea" | "number" | "boolean" | "select" | "secret";

/** One typed setting of a plugin's manifest (`Installed.settingFields`): the form's field. */
export interface PluginSettingField {
  id: string;
  label: string;
  type: PluginSettingType;
  group: string;
  description?: string;
  /** The environment variable the value reaches the plugin's process as. */
  env?: string;
  default?: string | number | boolean;
  /** Absent when the field has no choices. */
  options?: PluginSettingOption[];
  min?: number;
  max?: number;
}

/** One prompt block of a plugin's manifest (`Installed.promptEntries`). */
export interface PromptEntry {
  file: string;
  kind: string;
  name?: string;
  goal: string;
  targetKind: string;
  description?: string;
}

/** What one secret setting shows: whether it is set and the legacy four-character hint. Never the value. */
export interface PluginConfigSecret {
  set: boolean;
  hint: string;
}

/** `plugins.config`'s answer (`result.config`): the configuration as the form draws it. */
export interface PluginConfigView {
  values: Record<string, unknown>;
  secrets: Record<string, PluginConfigSecret>;
  disabledPrompts: string[];
  customPrompt: string;
  grants: Record<string, boolean>;
}

/** A save: any subset of the view; absent fields keep their stored value. */
export interface PluginConfigPatch {
  values?: Record<string, unknown>;
  /** `null` clears the secret from the keyring. */
  secrets?: Record<string, string | null>;
  disabledPrompts?: string[];
  customPrompt?: string;
  grants?: Record<string, boolean>;
}

/** One installed plugin (`plugins.list` and every post answered with `plugin`). */
export interface InstalledPlugin {
  id: string;
  name: string;
  version: string;
  kind: string;
  description?: string;
  enabled: boolean;
  /** Came from the signed registry; a folder install is always `false`. */
  signed: boolean;
  digest: string;
  /** Epoch milliseconds. */
  installedAt: number;
  dir: string;
  tools: number;
  prompts: number;
  hooks: number;
  settings: number;
  services: number;
  server: boolean;
  capabilities: PluginCapabilities;
  surfaces: string[];
  boosts?: string[];
  targets?: string[];
  panel?: PluginPanelSummary;
  settingsPage?: PluginSettingsPage;
  /** The GitHub repository the manifest names, when it does (updated by P8). */
  update?: { repo: string; asset?: string };
  checksum?: string;
  minAppVersion?: string;
  defaultEnabled: boolean;
  /** The manifest's settings; absent when it declares none. */
  settingFields?: PluginSettingField[];
  /** The manifest's prompt blocks; absent when it declares none. */
  promptEntries?: PromptEntry[];
}

/** One registry entry (`plugins.registry.search`). */
export interface RegistryEntry {
  id: string;
  name: string;
  description?: string;
  /** The newest version the index lists. */
  version: string;
  installed: boolean;
  installedVersion?: string;
  /** The newest registry version is newer than the installed one. */
  updateAvailable: boolean;
  /** The index declares a signature; it is verified at install. */
  signed: boolean;
  versions: number;
  minAppVersion?: string;
}

export interface PluginTool {
  name: string;
  description?: string;
}

/** `plugins.test`: one real handshake through the supervisor. */
export interface PluginTest {
  ok: boolean;
  id: string;
  pid: number;
  protocolVersion: string;
  server: string;
  version: string;
  tools: PluginTool[];
}

export interface PluginUsage {
  count: number;
  cpu: number;
  memoryMb: number;
}

/**
 * One service a plugin declares, as `plugins.usage` measures it: a process matched by its command
 * line, or a Docker container (or compose project) matched by name (`main/plugins/usage.ts:141-165`).
 * `reason` says why Docker could not be read, and only a container service carries it.
 */
export interface PluginServiceUsage {
  id: string;
  label: string;
  kind: "process" | "docker";
  running: boolean;
  count: number;
  cpu: number;
  memoryMb: number;
  reason?: string;
}

/** One row of `plugins.usage`. */
export interface PluginUsageRow {
  id: string;
  running: boolean;
  usage: PluginUsage;
  /** The services the manifest declares, measured; absent when it declares none. */
  services?: PluginServiceUsage[];
}

/** What a `plugins.update.check {id}` found: the GitHub release feed's answer (P8). */
export interface PluginUpdateState {
  status: "available" | "latest" | "error" | "unavailable";
  /** The installed version the feed compared against. */
  current: string;
  /** The newest version of the channel, when the feed named one. */
  latest?: string;
  /** The release page, for the "what changed" link. */
  pageUrl?: string;
  /** Why the feed could not be read, when `status` is `error`. */
  error?: string;
}

/** What a `plugins.update {id}` did (`result` of the answer). */
export interface PluginUpdateOutcome {
  from: string;
  to: string;
  /** The release page (GitHub) or the registry index URL (registry). */
  url?: string;
  source: "github" | "registry";
  /** The GitHub repository, on the `github` path. */
  repo?: string;
  /** The plugin's process was stopped for the swap. */
  stopped: boolean;
}

export const pluginList = signal<InstalledPlugin[]>([]);
/** A list has arrived; before that an empty list means "not read yet", not "nothing installed". */
export const pluginListed = signal(false);
export const pluginListError = signal<string | null>(null);
export const pluginError = signal<string | null>(null);
export const pluginNotice = signal<string | null>(null);
/** The flights in the air, by `op:id`: a button whose key is here is disabled. */
export const pluginFlights = signal<Record<string, true>>({});

/** The folder field's text (the install posts it trimmed). */
export const pluginFolder = signal("");
export const registryOpen = signal(false);
export const registryQuery = signal("");
/** `null` until a search ran; `[]` is a search that matched nothing. */
export const registryEntries = signal<RegistryEntry[] | null>(null);

/** The logs on screen: the last `plugins.logs` answer, one plugin at a time. */
export const pluginLogs = signal<{ id: string; lines: string[] } | null>(null);
/** The last handshake per plugin, shown as its notice. */
export const pluginTests = signal<Record<string, PluginTest>>({});
export const pluginUpdates = signal<Record<string, PluginUpdateState>>({});
/** The last update applied per plugin: the path it took, which is what the unsigned notice reads. */
export const pluginUpdateOutcomes = signal<Record<string, PluginUpdateOutcome>>({});
/** Running state and resource use per plugin (`plugins.usage`); `running` is what the card badges. */
export const pluginUsage = signal<Record<string, { running: boolean; usage?: PluginUsage; services?: PluginServiceUsage[] }>>({});
/** Which cards have their details open. */
export const pluginDetails = signal<Record<string, boolean>>({});
/** The confirmation on screen: turning a plugin with hooks on, or removing one. */
export const pluginConfirm = signal<{ kind: "enable" | "remove"; id: string } | null>(null);

/** The configuration form of each plugin: the host's view, or why it could not be read or saved. */
export const pluginConfigs = signal<Record<string, { view: PluginConfigView | null; error: string | null }>>({});
/** Which cards have their configuration form open. */
export const pluginConfigOpen = signal<Record<string, boolean>>({});
/** What a save is doing, for the form's status line. Absent when nothing was saved in this opening. */
export const pluginConfigStatus = signal<Record<string, "saving" | "saved">>({});
/** A folder dialog is in the air: the button that opens it is disabled, and one is never doubled. */
export const pluginPicking = signal(false);
/** Why a plugin's configuration server could not be started, per plugin: its card shows the message. */
export const pluginServerErrors = signal<Record<string, string>>({});

type PluginsOp =
  | "list"
  | "install.folder"
  | "registry.search"
  | "install.registry"
  | "update"
  | "update.check"
  | "enable"
  | "remove"
  | "test"
  | "logs"
  | "usage"
  | "config"
  | "server.start";

interface Waiting {
  op: PluginsOp;
  /** The plugin the post concerns; empty for `list`, `usage` and the registry search. */
  id: string;
  key: string;
}

interface Reply {
  rid?: unknown;
  op?: unknown;
  ok?: unknown;
  plugin?: unknown;
  plugins?: unknown;
  result?: unknown;
  error?: unknown;
}

const waiting = new Map<number, Waiting>();
const flights = new Set<string>();
const timers = new Map<number, ReturnType<typeof setTimeout>>();
let nextRid = 1;

/** The shell always answers; this only frees a button when the answer never comes. */
const FLIGHT_TIMEOUT_MS = 120_000;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function failureText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * The services of one `plugins.usage` row, kept only when they can be drawn: an entry without an
 * id, a label or a known kind is not a service, and a figure the host did not send is zero rather
 * than a guess (the card shows a dot and a count, not a fabricated charge).
 */
function readServices(value: unknown): PluginServiceUsage[] {
  if (!Array.isArray(value)) return [];
  const rows: PluginServiceUsage[] = [];
  for (const entry of value) {
    if (!isRecord(entry)) continue;
    if (typeof entry.id !== "string" || typeof entry.label !== "string") continue;
    if (entry.kind !== "process" && entry.kind !== "docker") continue;
    const figure = (raw: unknown): number => (typeof raw === "number" && Number.isFinite(raw) ? raw : 0);
    rows.push({
      id: entry.id,
      label: entry.label,
      kind: entry.kind,
      running: entry.running === true,
      count: figure(entry.count),
      cpu: figure(entry.cpu),
      memoryMb: figure(entry.memoryMb),
      ...(typeof entry.reason === "string" && entry.reason !== "" ? { reason: entry.reason } : {}),
    });
  }
  return rows;
}

function busy(flightsInAir: Record<string, true>): void {
  pluginFlights.set(flightsInAir);
}

/** A flight's key, for a button that must be disabled while its post is in the air. */
export const pluginBusy = (key: string): boolean => pluginFlights()[key] === true;

/** `<op>:<id>` of the buttons this page asks about. */
export const flightKey = (op: string, id = ""): string => `${op}:${id}`;

function release(key: string): void {
  if (!flights.delete(key)) return;
  const next: Record<string, true> = {};
  for (const other of flights) next[other] = true;
  busy(next);
}

function setList(list: InstalledPlugin[]): void {
  pluginList.set(list);
  pluginListed.set(true);
  pluginListError.set(null);
}

/** Replaces or appends one plugin from a post answered with `plugin`. */
function mergePlugin(plugin: InstalledPlugin): void {
  const current = pluginList();
  const at = current.findIndex((row) => row.id === plugin.id);
  setList(at < 0 ? [...current, plugin] : current.map((row) => (row.id === plugin.id ? plugin : row)));
}

// ---- The configuration form's memory -----------------------------------------------------------

/** One plugin's form state; absent means the form has not asked yet. */
const configState = (id: string): { view: PluginConfigView | null; error: string | null } =>
  pluginConfigs()[id] ?? { view: null, error: null };

function setConfigState(id: string, next: { view?: PluginConfigView | null; error?: string | null }): void {
  pluginConfigs.set({ ...pluginConfigs(), [id]: { ...configState(id), ...next } });
}

/** A refused read or save: the form shows this in its `TonePanel`, not in the page's banner. */
function failConfig(id: string, message: string): void {
  setConfigState(id, { error: message === "" ? t("plugins.failed") : message });
  clearConfigStatus(id);
}

function clearConfigStatus(id: string): void {
  const status = { ...pluginConfigStatus() };
  delete status[id];
  pluginConfigStatus.set(status);
}

/** A refused configuration server start: the card shows this in its `TonePanel`. */
function failPluginServer(id: string, message: string): void {
  pluginServerErrors.set({ ...pluginServerErrors(), [id]: message === "" ? t("plugins.failed") : message });
}

function setConfigStatus(id: string, status: "saving" | "saved"): void {
  pluginConfigStatus.set({ ...pluginConfigStatus(), [id]: status });
}

/**
 * The `result.config` body, narrowed to what the form reads. A scalar value is a setting value; an
 * array or an object there is not one and is dropped. Nothing here can carry a secret's value.
 */
function readConfigView(value: unknown): PluginConfigView | null {
  if (!isRecord(value)) return null;
  const values: Record<string, unknown> = {};
  if (isRecord(value.values)) {
    for (const [key, item] of Object.entries(value.values)) {
      if (typeof item === "string" || typeof item === "number" || typeof item === "boolean") values[key] = item;
    }
  }
  const secrets: Record<string, PluginConfigSecret> = {};
  if (isRecord(value.secrets)) {
    for (const [key, item] of Object.entries(value.secrets)) {
      if (isRecord(item)) secrets[key] = { set: item.set === true, hint: typeof item.hint === "string" ? item.hint : "" };
    }
  }
  const grants: Record<string, boolean> = {};
  if (isRecord(value.grants)) {
    for (const [key, item] of Object.entries(value.grants)) if (typeof item === "boolean") grants[key] = item;
  }
  return {
    values,
    secrets,
    disabledPrompts: Array.isArray(value.disabledPrompts) ? value.disabledPrompts.filter((key): key is string => typeof key === "string") : [],
    customPrompt: typeof value.customPrompt === "string" ? value.customPrompt : "",
    grants,
  };
}

/**
 * Posts one Plugins page command. `id` names the plugin for the flights that concern one (the
 * button that disables itself); the flight is keyed by `op:id`, so two cards are never blocked by
 * each other's check.
 */
export function postPlugins(op: PluginsOp, body: Record<string, unknown> = {}, id = ""): void {
  const key = flightKey(op, id);
  if (flights.has(key)) return;
  flights.add(key);
  busy({ ...pluginFlights(), [key]: true });
  const rid = nextRid++;
  waiting.set(rid, { op, id, key });
  timers.set(
    rid,
    setTimeout(() => {
      const held = waiting.get(rid);
      if (held === undefined) return;
      waiting.delete(rid);
      timers.delete(rid);
      release(held.key);
      if (held.op === "config") failConfig(held.id, t("work.error"));
      else if (held.op === "server.start") failPluginServer(held.id, t("work.error"));
      else if (held.op === "update.check") pluginUpdates.set({ ...pluginUpdates(), [held.id]: { status: "error", current: "", error: t("work.error") } });
      else if (held.op !== "usage") pluginError.set(t("work.error"));
    }, FLIGHT_TIMEOUT_MS),
  );
  try {
    host.post(`plugins.${op}`, { rid, ...body });
  } catch (error) {
    const held = waiting.get(rid);
    waiting.delete(rid);
    const timer = timers.get(rid);
    if (timer !== undefined) clearTimeout(timer);
    timers.delete(rid);
    if (held !== undefined) release(held.key);
    if (held?.op === "config") failConfig(held.id, failureText(error));
    else if (held?.op === "server.start") failPluginServer(held.id, failureText(error));
    else if (held?.op === "update.check") pluginUpdates.set({ ...pluginUpdates(), [held.id]: { status: "error", current: "", error: failureText(error) } });
    else pluginError.set(failureText(error));
  }
}

/** A refresh asked for while a list is in the air runs again when that answer lands. */
let listWanted = false;

/** The installed list, then the running state of each one. Called on open and on the `plugins` event. */
export function refreshPlugins(): void {
  if (flights.has(flightKey("list"))) {
    // The answer in the air was computed before the change that asked for this one.
    listWanted = true;
    return;
  }
  postPlugins("list");
  postPlugins("usage");
}

/** The first opening of the page in this session reads the list once; the `plugins` event keeps it current. */
let opened = false;
export function openPluginsPage(): void {
  if (opened) return;
  opened = true;
  refreshPlugins();
}

// ---- Actions ----------------------------------------------------------------------------------

export function installFromFolder(): void {
  const path = pluginFolder().trim();
  if (path === "") return;
  pluginError.set(null);
  pluginNotice.set(null);
  postPlugins("install.folder", { path });
}

export function searchRegistry(): void {
  pluginError.set(null);
  postPlugins("registry.search", { query: registryQuery().trim() });
}

/** Installs or updates one registry entry at the version the index showed. */
export function installFromRegistry(entry: RegistryEntry): void {
  pluginError.set(null);
  pluginNotice.set(null);
  if (entry.installed) postPlugins("update", { id: entry.id }, entry.id);
  else postPlugins("install.registry", { id: entry.id, version: entry.version }, entry.id);
}

/**
 * `Check for updates`: asks the GitHub release feed of this plugin, one post per plugin, without
 * blocking the other cards. The answer replaces the state of that id only.
 */
export function checkPluginUpdate(plugin: InstalledPlugin): void {
  pluginError.set(null);
  postPlugins("update.check", { id: plugin.id }, plugin.id);
}

/** `Update`: the path the manifest declares, GitHub or registry. Only offered once a check found one. */
export function applyPluginUpdate(plugin: InstalledPlugin): void {
  pluginError.set(null);
  postPlugins("update", { id: plugin.id }, plugin.id);
}

/** Turns a plugin on or off; one with hooks asks first, as the legacy did. */
export function setPluginEnabled(plugin: InstalledPlugin, enabled: boolean): void {
  pluginError.set(null);
  postPlugins("enable", { id: plugin.id, enabled }, plugin.id);
}

/** The toggle: a plugin with lifecycle hooks asks before it is turned on. */
export function togglePlugin(plugin: InstalledPlugin, enabled: boolean): void {
  if (enabled && plugin.hooks > 0) {
    pluginConfirm.set({ kind: "enable", id: plugin.id });
    return;
  }
  setPluginEnabled(plugin, enabled);
}

export function askRemovePlugin(plugin: InstalledPlugin): void {
  pluginConfirm.set({ kind: "remove", id: plugin.id });
}

export function runPluginTest(plugin: InstalledPlugin): void {
  pluginError.set(null);
  pluginNotice.set(null);
  postPlugins("test", { id: plugin.id }, plugin.id);
}

export function showPluginLogs(plugin: InstalledPlugin): void {
  pluginError.set(null);
  if (pluginLogs()?.id === plugin.id) {
    pluginLogs.set(null);
    return;
  }
  postPlugins("logs", { id: plugin.id }, plugin.id);
}

export function togglePluginDetails(id: string): void {
  pluginDetails.set({ ...pluginDetails(), [id]: !pluginDetails()[id] });
}

// ---- The configuration form --------------------------------------------------------------------

/**
 * Opens or closes one card's configuration form. Opening drops the previous answer and asks the
 * host again, as the legacy panel does when it mounts: the stored configuration may have changed
 * while the card was closed. A second opening while the read is in the air is dropped by the flight.
 */
export function openPluginConfig(plugin: InstalledPlugin): void {
  const id = plugin.id;
  if (pluginConfigOpen()[id] === true) {
    pluginConfigOpen.set({ ...pluginConfigOpen(), [id]: false });
    return;
  }
  const states = { ...pluginConfigs() };
  delete states[id];
  pluginConfigs.set(states);
  clearConfigStatus(id);
  pluginConfigOpen.set({ ...pluginConfigOpen(), [id]: true });
  postPlugins("config", { id }, id);
}

/** Reads the configuration of a form that is open and holds no answer yet. */
export function requestPluginConfig(id: string): void {
  if (configState(id).view !== null) return;
  postPlugins("config", { id }, id);
}

/**
 * Saves the form as one patch: the values on screen, the prompt blocks that are off, the custom
 * instructions and the grants, plus the secrets typed since the last answer. The host restarts the
 * plugin's process and answers with the new configuration, which is what repaints the form.
 */
export function savePluginConfig(id: string, patch: PluginConfigPatch): void {
  if (pluginBusy(flightKey("config", id))) return;
  setConfigState(id, { error: null });
  setConfigStatus(id, "saving");
  postPlugins("config", { id, patch }, id);
}

/** Clears one secret from the keyring; the host answers with the new configuration. */
export function clearPluginSecret(id: string, field: string): void {
  savePluginConfig(id, { secrets: { [field]: null } });
}

/** Asks the system for one folder and fills the install field with it. Cancelling changes nothing. */
export function pickPluginFolder(): void {
  if (pluginPicking()) return;
  pluginError.set(null);
  pluginPicking.set(true);
  try {
    host.post("ada.fs.pickFile", { directory: true });
  } catch (error) {
    pluginPicking.set(false);
    pluginError.set(failureText(error));
  }
}

/** Opens the plugin's own rail panel; a plugin without one has no panel to open. */
export function openPluginPanel(plugin: InstalledPlugin): void {
  if (plugin.panel === undefined) return;
  openPanel(`plugin:${plugin.id}`);
}

/**
 * Opens the plugin's configuration page: the host starts its local HTTP server (one flight per
 * plugin) and answers with the tokenised address, which opens in the Browser panel. A disabled
 * plugin cannot start it, and the card says why when the host refuses.
 */
export function startPluginServer(plugin: InstalledPlugin): void {
  if (!plugin.enabled || !plugin.server) return;
  const errors = { ...pluginServerErrors() };
  delete errors[plugin.id];
  pluginServerErrors.set(errors);
  postPlugins("server.start", { id: plugin.id }, plugin.id);
}

/** The card's confirmation: enable a plugin that runs hooks, or remove one. */
export function confirmPlugin(): void {
  const pending = pluginConfirm();
  pluginConfirm.set(null);
  if (pending === null) return;
  if (pending.kind === "enable") {
    const plugin = pluginList().find((row) => row.id === pending.id);
    if (plugin !== undefined) setPluginEnabled(plugin, true);
    return;
  }
  pluginError.set(null);
  postPlugins("remove", { id: pending.id }, pending.id);
}

export function cancelPluginConfirm(): void {
  pluginConfirm.set(null);
}

// ---- The answers ------------------------------------------------------------------------------

/** One capability line of the details: `net:`, `read:`, `write:`, `env:` and `secret:`, as the legacy. */
export function capabilityLines(plugin: InstalledPlugin): string[] {
  const caps = plugin.capabilities ?? {};
  return [
    ...(caps.network ?? []).map((value) => `net:${value}`),
    ...(caps.filesystem?.read ?? []).map((value) => `read:${value}`),
    ...(caps.filesystem?.write ?? []).map((value) => `write:${value}`),
    ...(caps.env ?? []).map((value) => `env:${value}`),
    ...(caps.secrets ?? []).map((value) => `secret:${value}`),
  ];
}

/** The one-line summary of a handshake, in the legacy's words (`plugin.notice.tested`). */
function testNotice(plugin: InstalledPlugin, test: PluginTest): string {
  const names = test.tools.map((tool) => tool.name);
  const summary = `${test.tools.length} ${t("plugins.tools")}`;
  return fmt(t("plugin.notice.tested"), {
    name: plugin.name,
    summary,
    tools: names.length > 0 ? ` · ${names.join(", ")}` : "",
  });
}

/**
 * The `plugins.update.check` body, narrowed to the four statuses the host answers. Anything else is
 * not a check and is reported as the page's failure rather than drawn as one.
 */
function readCheck(value: unknown): PluginUpdateState | null {
  if (!isRecord(value)) return null;
  const status = value.status;
  if (status !== "available" && status !== "latest" && status !== "error" && status !== "unavailable") return null;
  const current = typeof value.current === "string" ? value.current : "";
  return {
    status,
    current,
    ...(typeof value.latest === "string" && value.latest !== "" ? { latest: value.latest } : {}),
    ...(typeof value.pageUrl === "string" && value.pageUrl !== "" ? { pageUrl: value.pageUrl } : {}),
    ...(typeof value.error === "string" && value.error !== "" ? { error: value.error } : {}),
  };
}

/** The `plugins.update` `result` body: where the update came from is what the card's notice reads. */
function readUpdateOutcome(value: unknown): PluginUpdateOutcome | null {
  if (!isRecord(value)) return null;
  const source = value.source;
  if (source !== "github" && source !== "registry") return null;
  const from = typeof value.from === "string" ? value.from : "";
  const to = typeof value.to === "string" ? value.to : "";
  return {
    from,
    to,
    source,
    ...(typeof value.url === "string" && value.url !== "" ? { url: value.url } : {}),
    ...(typeof value.repo === "string" && value.repo !== "" ? { repo: value.repo } : {}),
    stopped: value.stopped === true,
  };
}

function settle(reply: Reply): void {
  const rid = typeof reply.rid === "number" ? reply.rid : -1;
  const held = waiting.get(rid);
  if (held === undefined) return;
  waiting.delete(rid);
  const timer = timers.get(rid);
  if (timer !== undefined) clearTimeout(timer);
  timers.delete(rid);
  release(held.key);
  const ok = reply.ok === true;
  const error = typeof reply.error === "string" ? reply.error : "";
  if (!ok) {
    if (held.op === "list") {
      pluginListError.set(error);
      if (listWanted) {
        listWanted = false;
        refreshPlugins();
      }
    } else if (held.op === "config") failConfig(held.id, error);
    else if (held.op === "server.start") failPluginServer(held.id, error);
    else if (held.op === "update.check") {
      // An unknown id is the only failed check; a feed that cannot be read is an `error` status.
      pluginUpdates.set({ ...pluginUpdates(), [held.id]: { status: "error", current: "", error: error === "" ? t("plugins.failed") : error } });
    } else pluginError.set(error === "" ? t("plugins.failed") : error);
    return;
  }
  switch (held.op) {
    case "list":
      setList(Array.isArray(reply.plugins) ? (reply.plugins as InstalledPlugin[]) : []);
      if (listWanted) {
        listWanted = false;
        refreshPlugins();
      }
      return;
    case "usage": {
      const rows = isRecord(reply.result) && Array.isArray(reply.result.plugins) ? (reply.result.plugins as PluginUsageRow[]) : [];
      const map: Record<string, { running: boolean; usage?: PluginUsage; services?: PluginServiceUsage[] }> = {};
      for (const row of rows) {
        const services = readServices(row.services);
        map[row.id] = {
          running: row.running === true,
          ...(row.usage === undefined ? {} : { usage: row.usage }),
          ...(services.length === 0 ? {} : { services }),
        };
      }
      pluginUsage.set(map);
      return;
    }
    case "install.folder": {
      const plugin = reply.plugin as InstalledPlugin | undefined;
      if (plugin === undefined) return;
      mergePlugin(plugin);
      pluginFolder.set("");
      pluginNotice.set(t("plugins.install"));
      refreshPlugins();
      return;
    }
    case "install.registry":
    case "update": {
      const plugin = reply.plugin as InstalledPlugin | undefined;
      if (plugin !== undefined) mergePlugin(plugin);
      if (held.op === "update") {
        // The update's own answer says where it came from; the check of that id ends at `latest`.
        const outcome = readUpdateOutcome(reply.result);
        if (outcome !== null) pluginUpdateOutcomes.set({ ...pluginUpdateOutcomes(), [held.id]: outcome });
        const to = outcome?.to ?? plugin?.version ?? "";
        pluginUpdates.set({ ...pluginUpdates(), [held.id]: { status: "latest", current: to, ...(to === "" ? {} : { latest: to }) } });
      }
      refreshPlugins();
      // The search's rows carry `installed` and `updateAvailable`: a new answer keeps them true.
      if (registryEntries() !== null) postPlugins("registry.search", { query: registryQuery().trim() });
      return;
    }
    case "update.check": {
      const check = readCheck(reply.result);
      if (check === null) {
        pluginUpdates.set({ ...pluginUpdates(), [held.id]: { status: "error", current: "", error: t("plugins.failed") } });
        return;
      }
      pluginUpdates.set({ ...pluginUpdates(), [held.id]: check });
      return;
    }
    case "registry.search": {
      registryEntries.set(Array.isArray(reply.plugins) ? (reply.plugins as RegistryEntry[]) : []);
      return;
    }
    case "enable": {
      const plugin = reply.plugin as InstalledPlugin | undefined;
      if (plugin !== undefined) mergePlugin(plugin);
      refreshPlugins();
      return;
    }
    case "remove": {
      const removed = isRecord(reply.result) ? reply.result : {};
      if (removed.removed === true) {
        const id = held.id;
        setList(pluginList().filter((row) => row.id !== id));
        const usage = { ...pluginUsage() };
        delete usage[id];
        pluginUsage.set(usage);
        const updates = { ...pluginUpdates() };
        delete updates[id];
        pluginUpdates.set(updates);
        const outcomes = { ...pluginUpdateOutcomes() };
        delete outcomes[id];
        pluginUpdateOutcomes.set(outcomes);
        const configs = { ...pluginConfigs() };
        delete configs[id];
        pluginConfigs.set(configs);
        const open = { ...pluginConfigOpen() };
        delete open[id];
        pluginConfigOpen.set(open);
        const serverErrors = { ...pluginServerErrors() };
        delete serverErrors[id];
        pluginServerErrors.set(serverErrors);
        clearConfigStatus(id);
        if (pluginLogs()?.id === id) pluginLogs.set(null);
      }
      refreshPlugins();
      return;
    }
    case "test": {
      if (!isRecord(reply.result)) return;
      const test = reply.result as unknown as PluginTest;
      pluginTests.set({ ...pluginTests(), [held.id]: test });
      const plugin = pluginList().find((row) => row.id === held.id);
      if (plugin !== undefined) pluginNotice.set(testNotice(plugin, test));
      refreshPlugins();
      return;
    }
    case "logs": {
      if (!isRecord(reply.result)) return;
      const id = typeof reply.result.id === "string" ? reply.result.id : held.id;
      const lines = Array.isArray(reply.result.lines) ? (reply.result.lines as string[]) : [];
      pluginLogs.set({ id, lines });
      return;
    }
    case "server.start": {
      const result = isRecord(reply.result) ? reply.result : {};
      const url = typeof result.url === "string" ? result.url.trim() : "";
      // The host answers with `http://127.0.0.1:<port>/?token=…`; only a web address opens.
      if (url === "" || !openBrowserUrl(url)) {
        failPluginServer(held.id, error);
        return;
      }
      return;
    }
    case "config": {
      const body = isRecord(reply.result) ? reply.result : {};
      const view = readConfigView(body.config);
      if (view === null) {
        failConfig(held.id, t("plugins.failed"));
        return;
      }
      setConfigState(held.id, { view, error: null });
      // A read leaves no status; a save says it landed, as the legacy's "Saved" line did. Saving
      // stops the plugin's process, so the card's running mark is read again rather than left stale.
      if (pluginConfigStatus()[held.id] === "saving") {
        setConfigStatus(held.id, "saved");
        refreshPlugins();
      } else clearConfigStatus(held.id);
      return;
    }
  }
}

/**
 * Wires the page and the rail: `plugins.reply` settles the posts above, the `plugins` event (sent by
 * the shell after a change, and read by the rail too) refreshes the list and the snapshot, and
 * `ada.fs.picked` fills the folder field of a dialog this page asked for. Call once from the root.
 */
export function connectPlugins(): void {
  host.on<Reply>("plugins.reply", settle);
  host.on<{ plugins?: unknown }>("plugins", (data) => {
    if (!Array.isArray(data?.plugins)) return;
    // The rail reads the snapshot's summary list; the page's entries carry the counts and the
    // capabilities, so the list is read again instead of widening the event.
    snapshot.set({ ...snapshot(), plugins: data.plugins as PluginSummary[] });
    if (opened) refreshPlugins();
  });
  host.on<{ action?: unknown; paths?: unknown; cancelled?: unknown; error?: unknown }>("ada.fs.picked", (data) => {
    // Another picker's answer (the chat's attachments) is not this page's, and a dialog this page
    // did not open has no field to fill.
    if (!pluginPicking() || data?.action !== "ada.fs.pickFile") return;
    pluginPicking.set(false);
    if (data.cancelled === true) return;
    if (typeof data.error === "string" && data.error !== "") {
      pluginError.set(data.error);
      return;
    }
    const paths = Array.isArray(data.paths) ? data.paths.filter((path): path is string => typeof path === "string" && path !== "") : [];
    if (paths.length > 0) pluginFolder.set(paths[0]);
  });
}
