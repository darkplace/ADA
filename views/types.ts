// The JSON snapshot the Rust shell builds in `ada-app/src/snapshot.rs` and hands over through
// `host.params.snapshot` (at load) and the `ada.snapshot` host event (on refresh). Nothing in
// this directory contains ADA data: every row comes from that snapshot.
export type Screen = "explore" | "studio" | "projects" | "tasks" | "task" | "settings";
export type StudioSection = "create" | "media" | "examples";
export type Lang = "en" | "es" | "ca" | "fr" | "pt" | "de" | "it" | "zh" | "ja" | "ko" | "ar" | "uk" | "ru" | "hi";

export interface Asset {
  id: string;
  section: string;
  group: string;
  title: string;
  prompt: string;
  kind: string;
  file: string;
  model: string | null;
  source?: string | null;
  status: string;
  workflow: string;
  /** A picture of a video, an audio or a model, relative to the examples folder. Null for an image. */
  poster?: string | null;
}

export type AppProjectKind = "web" | "desktop" | "game2d" | "api" | "video";

/** One claim of an acceptance report (`pipeline/acceptance.rs` `Claim`). */
export interface Claim {
  id: string;
  criterion?: string;
  kind?: string;
  text: string;
  passed: boolean;
  expected?: string;
  actual?: string;
  artifact?: string;
}

/** One open question of an acceptance report (`pipeline/acceptance.rs` `Unknown`). */
export interface AcceptanceUnknown {
  id: string;
  criterion?: string;
  kind?: string;
  text: string;
  value?: string;
}

/** One deterministic check of an acceptance report (`pipeline/acceptance.rs` `CheckResult`). */
export interface AcceptanceCheck {
  id: string;
  kind: string;
  title: string;
  required: boolean;
  weight?: number;
  passed: boolean;
  exitCode?: number | null;
  output?: string;
  error?: string | null;
  claims?: Claim[];
  unknowns?: AcceptanceUnknown[];
}

/** The acceptance report the pipeline stores on a stage (`pipeline/acceptance.rs` `AcceptanceReport`). */
export interface AcceptanceReport {
  runId: string;
  phase: string;
  round: number;
  maxRounds: number;
  threshold: number;
  score: number;
  passed: boolean;
  refinable: boolean;
  stopReason?: string;
  artifacts: string[];
  criteria?: unknown[];
  checks: AcceptanceCheck[];
  claims: Claim[];
  unknowns: AcceptanceUnknown[];
}

export interface PipelineStage {
  id: string;
  title: string;
  taskId: string | null;
  gate: string | null;
  output: string;
  produces?: string[];
  status: "pending" | "working" | "confirm" | "checking" | "interrupted" | "failed" | "passed";
  result: { ok: boolean; exitCode: number | null; output: string; error: string | null } | null;
  error: string | null;
  corrections: number;
  acceptance?: AcceptanceReport;
}

export interface PipelineRun {
  id: string;
  projectId: string;
  kind: AppProjectKind;
  status: "running" | "failed" | "done" | "abandoned";
  stages: PipelineStage[];
}

export interface Project {
  id: string;
  name: string;
  /** Stored order (`sort_order`); the snapshot already lists projects in this order. */
  sortOrder?: number;
  /** Project identity: `""` is the default Folder glyph; `glyph:<Name>` or `emoji:<text>`. */
  icon?: string;
  /** Identity palette id (`violet`, `emerald`, ...), or `""` for the neutral tone. */
  color?: string;
  goal: string;
  kind?: AppProjectKind | "reverse" | "";
  brief?: string;
  /** The automatic Spec and ADR state, read from the snapshot (`docs/spec.md`, `docs/adr/*.md`). */
  spec?: ProjectSpec;
  pipeline?: PipelineRun | null;
  targetKind: string;
  targetPath: string;
  targetEngines?: string[];
  provider: string;
  model: string;
  updatedAt: number;
  createdAt: number;
  sourceRoot: string;
  folder: string;
  ownsFolder: boolean;
  specialistRuntime: string;
  specialistModel: string;
  specialistEffort: string;
  specialistRotate: boolean;
  localModel: string;
  starterRequest: string;
  privateUseAcknowledged: boolean;
  /** Counts only: the chains and the analysis are read-only in the views. */
  orchestratorChain: number;
  specialistChain: number;
  /** The specialist chain in order. `account` and `baseUrl` stay in the database. */
  specialistTargets: SpecialistTarget[];
  orchestratorEffort?: string;
  orchestratorRotate?: boolean;
  orchestratorTargets?: ChainTarget[];
  hasAnalysis: boolean;
  taskCount: number;
  /** Which other app is running a task of the project (the legacy shared-data-folder lock), when the shell reports one. */
  heldBy?: { app: "desktop" | "tui"; pid: number } | null;
}

/** A project's automatic Spec and ADR state as the snapshot reports it. */
export interface ProjectSpec {
  present: boolean;
  specPath?: string | null;
  adrPath?: string | null;
  generating?: boolean;
  error?: string | null;
}

/** The shell's `ada.project.spec` notice: automatic Spec/ADR generation finished for a project. */
export interface ProjectSpecEvent {
  projectId?: string;
  taskId?: string;
  ok?: boolean;
  specPath?: string;
  adrPath?: string;
  code?: string;
  error?: string;
}

export interface SpecialistTarget {
  runtime: string;
  model: string;
  effort: string | null;
  engine: string | null;
  provider: string | null;
  source: string | null;
}

export interface Task {
  id: string;
  projectId: string;
  title: string;
  state: string;
  provider: string;
  model: string;
  tokensIn: number;
  tokensOut: number;
  /** Orchestrator plus specialist USD, as the native table shows it. */
  costUsd: number;
  /** False when a contributing call reported no price and the model is not declared free. */
  costKnown?: boolean;
  updatedAt: number;
  createdAt: number;
  /** The task's own provider and model; empty means it inherits the project's. */
  ownProvider: string;
  ownModel: string;
  permissionMode: string;
  inWork: boolean;
  pinned: boolean;
  archived: boolean;
  request: string;
  result: string;
  error: string;
  /** The task's goal as stored (`TaskGoal`), or null when it has none. */
  goal: TaskGoal | null;
  /** The task's own orchestrator effort; null (or absent) means it inherits the default. */
  orchestratorEffort?: string | null;
  /** Questions this task is waiting on, oldest first (`pending_questions` in the shell's snapshot). */
  questions?: SnapshotQuestion[];
  /** Questions already settled for this task, oldest first (`answered_questions` in the snapshot). */
  answeredQuestions?: SnapshotAnsweredQuestion[];
  /** Terminal outcome of the task's last turn, when the snapshot carries it. */
  outcome?: string | null;
  turnOutcome?: string | null;
  turn_outcome?: string | null;
  lastOutcome?: string | null;
  lastTurnOutcome?: string | null;
}

/** The kinds of question an agent may ask (the legacy `QUESTION_KINDS`). */
export type QuestionKind = "choice" | "yesno" | "number" | "text";

/** An answer as the question's kind calls for (the legacy `AnswerSchema`). */
export type Answer = string | number | boolean;

/** The question an agent asked (the legacy `QuestionSchema`), as `ada.chat.question` carries it. */
export interface ChatQuestion {
  /** The question, as the person reads it. */
  prompt: string;
  /** Why the answer is needed now. */
  reason: string;
  kind: QuestionKind;
  /** The options, for `choice` only. */
  choices?: string[];
  /** What is used when the person does not answer in time. */
  default: Answer;
}

/** One question a task waits on: the `question.asked` payload plus the task it belongs to. */
export interface TaskQuestion {
  taskId: string;
  questionId: string;
  question: ChatQuestion;
  /** Who asks: `orchestrator`, or `specialist` for a delegated turn. */
  agent: string;
  /** When it was asked (the snapshot fills it from the event); 0 when the source did not say. */
  at?: number;
}

/**
 * A pending question as the snapshot lists it (`tasks[].questions`): the `question.asked` payload
 * plus `at`. It carries no task id, because it is shown inside its task; the views stamp it.
 */
export type SnapshotQuestion = Omit<TaskQuestion, "taskId">;

/**
 * A settled question as the snapshot lists it (`tasks[].answeredQuestions`): the `question.asked`
 * payload plus the answer and origin from its `question.answered` event. It carries no task id,
 * because it is shown inside its task.
 */
export interface SnapshotAnsweredQuestion {
  questionId: string;
  question: ChatQuestion;
  agent: string;
  at?: number;
  answer: Answer;
  origin: string;
}

/** One specialist report, derived by the shell from a task's `specialist.*` event. */
export interface Analysis {
  /** The event's id. */
  id: string;
  projectId: string;
  taskId: string;
  /** The task's current state. */
  state: string;
  objective: string;
  /** How many pieces of evidence the report carries. */
  evidence: number;
  createdAt: number;
}

/** A question an analysis left open (or settled) in the project's ledger. */
export interface Unknown {
  id: string;
  projectId: string;
  question: string;
  severity: "low" | "medium" | "high";
  probes: string[];
  /** What would settle it. */
  settle: string;
  /** The event that raised it; null when none is recorded. */
  raisedBy: string | null;
  /** The event that closed it; null while it is open. */
  closedBy: string | null;
  /** Why it is closed; empty while open. */
  resolution: string;
  createdAt: number;
  updatedAt: number;
}

export interface TaskGoalAudit {
  at: number;
  progress: boolean;
  complete: boolean;
  reason: string;
  model: string;
}

/** The objective a task keeps working toward (the legacy `TaskGoal`, camelCase as stored). */
export interface TaskGoal {
  id: string;
  objective: string;
  status: "active" | "paused" | "blocked" | "budgetLimited" | "complete";
  tokenBudget: number;
  baselineTokens: number;
  tokensUsed: number;
  turnsUsed: number;
  maxTurns: number;
  failStreak: number;
  statusReason: string;
  autoContinue: boolean;
  pausedForPermission: boolean;
  createdAt: number;
  updatedAt: number;
  lastAudit?: TaskGoalAudit;
}

/** The right-hand dock as stored under the legacy `panel.state` key. */
export interface PanelStateDoc {
  /** The open panel; null while the dock is collapsed to its rail. */
  active: string | null;
  width: number;
  pinned: string[];
  /** Custom order of the rail glyphs; absent means the default grouped order. */
  order?: string[];
  /** Version of the stored rail layout (`panel.rs`); absent in old documents. */
  railVersion?: number;
}

/** The values the forms offer: the shell takes them from the domain enums, the views keep no copy. */
export interface Choices {
  goals: string[];
  targetKinds: string[];
  providers: string[];
  specialistRuntimes: string[];
  specialistEfforts: string[];
  permissionModes: string[];
  permissionDefault: string;
  limits: { name: number; title: number; model: number; text: number };
}

/** How a model reaches its provider: a saved Console key or the installed OpenCode CLI. */
export type ModelRoute = "key" | "cli";

/** Effective route per provider and model (`providerId -> modelId -> route`) from the snapshot. */
export type ModelRouteMap = Record<string, Record<string, ModelRoute>>;

/** Routes the shell reports for a provider. `access` may carry one or both (`both`/list). */
export type ProviderAccess = ModelRoute | "both" | "none" | readonly ModelRoute[];

/** Non-secret label of where a provider's credential was resolved from. */
export type CredentialSource = "settings-env" | "keyring" | "env" | "cli-auth" | "none";

/** Shared credential state reported by the shell: present alone is not a valid credential. */
export type CredentialState = "missing" | "present" | "rejected";

/** One catalog or custom provider as `ada-app` serializes it, plus the key presence. */
export interface Provider {
  id: string;
  label: string;
  kind?: string;
  baseUrl: string;
  editableBaseUrl?: boolean;
  keyRequired: boolean;
  /** Real access routes reported by the shell (`key` for Console/credentials, `cli` for the installed OpenCode CLI). */
  access?: ProviderAccess | null;
  /** Whether the installed OpenCode CLI route is ready for free OpenCode models. */
  cliReady?: boolean;
  defaultModel: string;
  models: string[];
  /** Whether the provider accepts a typed model id outside the detected list (`local`, custom, plugin adapters). */
  openCatalog: boolean;
  keyPlaceholder: string;
  efforts: string[] | null;
  /** Whether the provider/model declares reasoning levels; absent or false means no invented levels. */
  effortSupported?: boolean | null;
  contextTokens?: number | null;
  billed?: boolean | null;
  sessionHeader?: string | null;
  docsUrl?: string;
  customUrl?: boolean;
  custom?: boolean;
  /** Whether the keyring holds a key for it; `null` when the keyring could not be read. Never the key. */
  hasKey: boolean | null;
  /** Non-secret source of the resolved credential (`settings-env`, `keyring`, `env`, `cli-auth`, `none`). */
  credentialSource?: CredentialSource;
  /** Shared credential state (`missing`, `present`, `rejected`); a rejected credential is never ready. */
  credentialState?: CredentialState;
  /**
   * Whether the provider can be used right now: a saved credential, the installed OpenCode CLI
   * route, or a configured local endpoint with a real detection. `keyRequired:false`/`freeTier`
   * alone never make it available. Settings and First Run list every row; readiness requires it.
   */
  available: boolean;
}

export interface KeyringStatus {
  /** `secret-service` (production) or `memory (tests/evidence only)`. */
  backend: string;
  available: boolean;
  error: string | null;
}

export interface ThemeChoice {
  id: string;
  label: string;
  dark: boolean;
  /** Surface, primary, card and text colours, as `#rrggbb`. */
  swatch: string[];
}

/** The lists and ranges the Settings controls offer; the shell takes them from the settings module. */
export interface SettingsChoices {
  themes: ThemeChoice[];
  languages: { code: string; label: string; dir: string }[];
  uiFontSizes: number[];
  /** Interface font ids the shell accepts (`system`, `inter`, `geist`). */
  uiFonts: string[];
  /** Terminal font ids the shell accepts (`system`, `cascadia`, `jetbrains`, `fira`, `ibm`). */
  terminalFonts: string[];
  monoFonts: string[];
  densities: string[];
  updateChannels: string[];
  codeSandboxes: string[];
  followUps: string[];
  retentionActions: string[];
  permissionModes: string[];
  budgetProviders: string[];
  cornerRadius: { min: number; max: number; default: number };
  ranges: Record<string, [number, number]>;
}

/**
 * The legacy settings document (`app.settings`). Every field is here as the shell stores it; the
 * views read the ones their sections edit and carry the rest through unchanged.
 */
export interface SettingsDoc {
  [key: string]: unknown;
}

export interface ChainTarget {
  provider?: string; model: string; effort?: string; runtime?: string;
  engine?: string; account?: string; source?: string; baseUrl?: string;
}
export interface WorkspaceChoices {
  runtimes: { id: string; models: string[]; label?: string; defaultModel?: string }[];
  orchestratorEfforts: string[]; specialistEfforts: string[];
  sources: string[]; jevProviders: string[];
  docker: { status: string; reason: string; version?: string };
}
/** One stored chat row. Evidence bodies stay in the database; only the count is on the wire. */
export interface Attachment {
  path: string;
  name: string;
  size: number;
}

export interface ChatMessage {
  attachments?: Attachment[];
  id: string;
  role: string;
  body: string;
  /** Model reasoning of an assistant step, kept apart from the visible answer body. */
  reasoning?: string | null;
  /** The state the message's own controls keep (`ada.chat.context.set`); `{}` when none. */
  context?: Record<string, unknown>;
  createdAt: number;
  ordinal: number;
  evidenceCount: number;
  /** Tool-result rows only: the call this row answers and the tool that ran (null if not stored). */
  callId?: string;
  tool_call_id?: string | null;
  tool?: string | null;
  /** Tool-result rows only: the stored terminal status (completed, failed or cancelled). */
  status?: string | null;
  toolStatus?: string | null;
  tool_status?: string | null;
}

/** What one file of a patch does (legacy `PatchFile["status"]`). */
export type PatchStatus = "added" | "modified" | "deleted";

/** Where a proposed patch stands (legacy `PatchState`). */
export type PatchState = "proposed" | "approved" | "rejected" | "applied" | "conflict";

/** One file of a patch, as the review lists it (legacy `PatchFile`). */
export interface PatchFile {
  path: string;
  status: PatchStatus;
  added: number;
  removed: number;
}

/**
 * A proposed change to the project's files and the diff the card draws (legacy `PatchView`). The new
 * contents are not part of the record; applying replays whole files, never this text.
 */
export interface Patch {
  id: string;
  taskId: string;
  /** The turn's step that proposed it. */
  stepId: string;
  state: PatchState;
  files: PatchFile[];
  /** The unified diff the review shows. Presentation only. */
  diff: string;
  /** The files whose originals no longer matched when applying found them changed. */
  conflicts: string[];
  createdAt: number;
}

/** One task event, as the shell records it: kind, summary, time and the payload it carried. */
export interface TaskEventRow {
  id: number;
  at: number;
  kind: string;
  summary: string;
  agent?: string;
  state?: string;
  stepId?: string;
  truncated?: boolean;
  /** What the event carried (a delegation's target and brief, a tool's files, a report): read loosely. */
  payload?: Record<string, unknown>;
}

export interface RefusalAlternative {
  runtime: string;
  model: string;
}

export interface ChatRefusal {
  taskId: string;
  callId: string;
  runtime: string;
  model: string;
  reason: string;
  alternatives: RefusalAlternative[];
}

/**
 * The one task the shell attached to this snapshot. Null means no conversation was loaded.
 * A snapshot never carries every task's messages.
 */
export interface OpenTask {
  id: string;
  messages: ChatMessage[];
  events: TaskEventRow[];
  /** The whole task's patches, oldest first: a proposed one no turn waits on is decided by hand. */
  patches?: Patch[];
  error: string | null;
  /** Counted by the shell from this task's events; null when the events could not be read. */
  counters?: { calls: number; delegations: number } | null;
  /** Input and cache tokens of the task's last `model.call`; null or absent without one. */
  context?: TaskContext | null;
  /** Pending safeguard refusal waiting on the user's choice, when the snapshot carries it. */
  refusal?: ChatRefusal | null;
  /** True while the task has events older than `events` (the shell sends the newest page). */
  hasOlder?: boolean;
  /** The id of the oldest event in `events`: the cursor for `ada.task.history`. */
  firstEventId?: number | null;
  /** Terminal outcome of the task's last turn, when the snapshot carries it. */
  outcome?: string | null;
  turnOutcome?: string | null;
  turn_outcome?: string | null;
  lastOutcome?: string | null;
  lastTurnOutcome?: string | null;
}

/** The context the last model call used, plus the running turn's usage. */
export interface TaskContext {
  tokensIn: number;
  cacheTokens: number;
  /** Turn-cumulative output tokens of the live turn or the last recorded measurement. */
  tokensOut?: number;
  contextTokens?: number;
  maxContextTokens?: number;
  compacting?: boolean;
  /** Turn-cumulative USD cost; 0 when unknown, for compatibility. */
  costUsd?: number;
  /** True only when the displayed cost is fully known (reported or explicitly free). */
  costKnown?: boolean;
}

/** The `ada.task.history` event: one older page of a task's events. */
export interface TaskHistoryPage {
  taskId: string;
  events: TaskEventRow[];
  hasOlder: boolean;
  firstEventId: number | null;
}

/** The shell's answer to `ada.task.plan.generate`: the stored plan source/counts, or its error. */
export interface TaskPlanGenerateReply {
  requestId?: string;
  ok?: boolean;
  taskId?: string;
  source?: string;
  sections?: number;
  steps?: number;
  error?: string;
}

/** One process named by the OS GPU probe as holding the card, with the MiB it holds. */
export interface GpuHolder {
  name: string;
  usedMiB: number;
}

/** One reading of the card (`assets.gpu.status`). The numbers are MiB, as the driver reports them. */
export interface GpuStatus {
  available: boolean;
  totalMiB?: number;
  usedMiB?: number;
  freeMiB?: number;
  holders?: GpuHolder[];
  /** Why there is no reading, when `available` is false. */
  error?: string;
  checkedAt?: number;
  /** Neutral driver/OS probe fields: platform, name, backend, unified memory and detail. */
  platform?: string;
  name?: string;
  backend?: string;
  unified?: boolean;
  detail?: string;
}

/** The answer of `assets.gpu.release`: which engine let go, and a fresh reading of the card. */
export interface GpuRelease {
  released: boolean;
  local?: boolean;
  comfyui?: boolean;
  status?: GpuStatus;
  checkedAt?: number;
}

/** The answer of `integrations.jev.models`: FreeLLMAPI's decision models (never chat models). */
export interface JevDecisionModels {
  provider: string;
  models: string[];
  error?: string;
}

/** Why a media-engine probe ended as it did (`assets.engine.test`). */
export type EngineTestState = "ready" | "unreachable" | "failed" | "not-installed" | "not-local" | "no-url" | "invalid-url";

/** The probe of one media engine, run against the endpoint and model it was given. */
export interface EngineTest {
  engine: string;
  ok: boolean;
  status: EngineTestState;
  version?: string | null;
  /** The engine's own reason when it did not answer, or the driver's refusal. */
  error?: string | null;
  url?: string;
  choices?: string[];
  latencyMs?: number;
  /** The executable found on `PATH` for Piper and Whisper. */
  binary?: string | null;
  model?: string | null;
  /** Whether the configured voice or model names an existing file, when it looks like a path. */
  modelFile?: boolean | null;
  checkedAt?: number;
}

export interface IntegrationCheckItem {
  id: string;
  label: string;
  state: "ok" | "failed" | "missing" | "unavailable";
  detail?: string;
  fix?: { action: string; label: string };
}

export interface IntegrationActionItem {
  id: string;
  label: string;
}

export interface IntegrationActionResult {
  requestId?: string;
  id: string;
  action: string;
  ok: boolean;
  detail?: string;
  error?: string;
}

/** The last check of one integration (`integrations.check {id}`). `ok` only after its probe ran. */
export interface IntegrationStatus {
  state: "ok" | "failed" | "missing" | "unavailable";
  detail?: string;
  code?: string;
  latencyMs?: number;
  checkedAt?: number;
  version?: string;
  checks?: IntegrationCheckItem[];
  actions?: IntegrationActionItem[];
}

/** The answer of `integrations.jev.test`: the legacy `JevStatus`. `provider` and `latencyMs` exist only when a provider answered. */
export interface JevStatus {
  ok: boolean;
  model: string;
  provider?: string | null;
  latencyMs?: number;
  /** The legacy sentence saying why nobody answered. */
  error?: string | null;
}

/** The rail part of an installed plugin's manifest (`plugin.panel`). */
export interface PluginPanelSummary {
  title: string;
  /** One of the manifest's `PANEL_ICONS` (`plug`, `shield`, `bug` …). */
  icon: string;
  /** One of the manifest's `PANEL_TONES` (`primary`, `success`, `warning`, `violet`, `rose`). */
  tone: string;
  /** An SVG or PNG inside the plugin folder, when it ships its own mark. */
  iconFile?: string;
}

/** One prompt-pack block surfaced by an installed plugin. */
export interface PluginPromptPackInfo {
  id?: string;
  file?: string;
  kind?: string;
  name?: string;
  goal?: string;
  targetKind?: string;
  description?: string;
  enabled?: boolean;
}

/** One hook declared by an installed plugin. */
export interface PluginHookInfo {
  id?: string;
  event?: string;
  phase?: "before" | "after" | string;
  tool?: string;
  description?: string;
}

/** One provider adapter declared by a plugin (`PluginKind::Provider`). */
export interface PluginProviderAdapter {
  pluginId?: string;
  id?: string;
  label: string;
  baseUrl: string;
  models?: string[];
  model?: string;
}

/** One specialist mount surface declared by a plugin (`PluginSurface::Specialist`). */
export interface PluginSpecialistMount {
  id?: string;
  runtime?: string;
  label?: string;
  path?: string;
  description?: string;
}

/** One installed plugin, as `plugin-engine`'s `Summary` serializes it into the snapshot (the rail's fields). */
export interface PluginSummary {
  id: string;
  name: string;
  version: string;
  kind: string;
  description?: string;
  enabled: boolean;
  signed: boolean;
  panel?: PluginPanelSummary;
  /** How many tools the manifest declares. */
  tools: number;
  /** How many prompt-pack entries the manifest carries. */
  prompts: number;
  boosts?: string[];
  targets?: string[];
  promptPacks?: PluginPromptPackInfo[];
  hooks?: PluginHookInfo[] | number;
  providerAdapters?: PluginProviderAdapter[];
  specialistMounts?: PluginSpecialistMount[];
}

export type GameState =
  | { status: "idle" | "choosing" | "playing" | "exporting" }
  | { status: "exported"; dir: string }
  | { status: "error"; error: string };

export type EngineId = "comfyui" | "piper" | "whisper" | "local";

export interface EngineLifecycle {
  state: "stopped" | "starting" | "ready" | "error";
  reason: string | null;
  startedByAda: boolean;
  busy: boolean;
  canStart: boolean;
  profile: string | null;
}

export interface DetectionEngine {
  id: string;
  name: string;
  ready: boolean;
  version: string | null;
  program: string | null;
  needs: string | null;
}

export interface DetectionToolchain {
  id: string;
  name: string;
  found: boolean;
  path: string | null;
  version: string | null;
  neededFor: string | null;
}

export interface DetectionStack {
  value: string;
  label: string;
  destination: string;
  capabilities: string[];
}

export interface DetectionAgent {
  id: string;
  name: string;
  kind: string;
  detected: boolean;
  path: string | null;
  needsKey?: boolean | null;
  reason: string | null;
}

export interface DetectionRea {
  state: string;
  directory: string | null;
  version: string | null;
  node: string | null;
  error: string | null;
}

export interface DetectionDoctorCheck {
  name: string;
  status: string;
  message: string;
  remediation: string | null;
}

/** The shell's real platform probe (`ada-app/src/detection`): null while the probe runs, absent in old shells. */
export interface DetectionSnapshot {
  engines: DetectionEngine[];
  toolchains: DetectionToolchain[];
  stacks: DetectionStack[];
  agents: DetectionAgent[];
  rea: DetectionRea;
  doctor: DetectionDoctorCheck[];
}

/** Sculta's real status as carried by the host's local game-asset detection. */
export interface GameAssetScultaDetection {
  available: boolean;
  binaryPath?: string;
  version?: string | null;
}

/** Blender resolved from `BLENDER_BIN` or PATH by the host's local game-asset detection. */
export interface GameAssetBlenderDetection {
  available: boolean;
  path?: string;
  version?: string | null;
}

/** Local 3D game-asset tooling detected by the host; `localReady` is true only when both are available. */
export interface GameAssetsDetection {
  sculta: GameAssetScultaDetection;
  blender: GameAssetBlenderDetection;
  localReady: boolean;
}

/** What produced a quality metric (`ada-app/src/quality.rs`). */
export type QualitySource = "pipeline" | "builder" | "specialist";

export interface QualityClaims {
  total: number;
  passed: number;
  failed: number;
}

/** One pipeline/Builder round or specialist check event (`ada-app/src/quality.rs`). */
export interface QualityMetric {
  source: QualitySource;
  runId: string;
  taskId?: string;
  projectId?: string;
  round: number;
  attempt: number;
  passed: boolean;
  score?: number;
  threshold?: number;
  claims: QualityClaims;
  unknowns: number;
  corrections: number;
  repairs: number;
  rejected: boolean;
  rejectionReason?: string;
  stopReason?: string;
  errorKind?: string;
  contractFailures: number;
  unverifiedEvidence: number;
  timestamp: number;
  phase?: string;
  checkKind?: string;
}

/** Totals and rates over a set of quality metrics. Rates are fractions (`0.25`) or null when empty. */
export interface QualityTotals {
  rounds: number;
  passedRounds: number;
  failedRounds: number;
  rejected: number;
  claimsTotal: number;
  claimsPassed: number;
  claimsFailed: number;
  unknowns: number;
  corrections: number;
  repairs: number;
  contractFailures: number;
  unverifiedEvidence: number;
  passRate: number | null;
  claimPassRate: number | null;
  rejectionRate: number | null;
}

export interface QualityRunSummary {
  runId: string;
  projectId?: string;
  taskId?: string;
  sources: QualitySource[];
  totals: QualityTotals;
  metrics: QualityMetric[];
}

/** `snapshot.quality` and the `quality.metrics` event's summary payload. */
export interface QualitySummary {
  schema: number;
  totals: QualityTotals;
  runs: QualityRunSummary[];
  /** Echoed by `quality.metrics` when the query was filtered by project. */
  projectId?: string;
}

/** The NSH theme the shell builds from the saved appearance (`theme.rs` `nsh_theme_json`). */
export interface SnapshotTheme {
  name?: string;
  cssVars: {
    theme?: Record<string, string | number>;
    light?: Record<string, string | number>;
    dark?: Record<string, string | number>;
  };
}

/** The macOS tray menu labels the shell localizes (`tray.rs`), and its tooltip. */
export interface SnapshotTray {
  tooltip?: string;
  open?: string;
  newProject?: string;
  settings?: string;
  quit?: string;
}

/** One model's effort declaration: a plain list, or an object carrying `effortSupported`. */
export type ModelEffortsValue = string[] | { efforts?: string[] | null; effortSupported?: boolean | null };

/** The `modelEfforts` snapshot map: `providerId -> modelId -> declared levels`. */
export type ModelEffortsMap = Record<string, Record<string, ModelEffortsValue>>;

/** Declared capabilities of one model: absent fields mean the catalog did not declare them. */
export type ModelCaps = { tools?: boolean; reasoning?: boolean; vision?: boolean };

/** The `modelFree` snapshot map: `providerId -> modelId -> free`. */
export type ModelFreeMap = Record<string, Record<string, boolean>>;

/** The `modelCaps` snapshot map: `providerId -> modelId -> capabilities`. */
export type ModelCapsMap = Record<string, Record<string, ModelCaps>>;

/** The `ada.provider.models` refresh payload: everything the provider catalog reports. */
export interface ProviderModelRefresh {
  providerId?: string;
  provider?: string;
  models?: string[];
  efforts?: unknown;
  contexts?: unknown;
  maxOutputs?: unknown;
  modelMaxOutputs?: unknown;
  free?: unknown;
  caps?: unknown;
  error?: string | null;
}

export interface Snapshot {
  /** The live NSH theme (colours, radius and mono family) and whether it is dark. */
  theme?: SnapshotTheme | null;
  themeDark?: boolean;
  /** The localized macOS tray labels; Linux keeps its Rust tray. */
  tray?: SnapshotTray | null;
  /** Prompt-quality metrics from the store (`ada-app/src/quality.rs`). */
  quality?: QualitySummary;
  engineLifecycle?: Record<EngineId, EngineLifecycle>;
  /** Platform detection; `null` while the shell has not answered yet, absent in a shell without it. */
  detection?: DetectionSnapshot | null;
  /** Real host detection of Sculta and Blender for local 3D game assets; absent in old shells. */
  gameAssets?: GameAssetsDetection | null;
  /** The own Builder: detected coding agents, finished runs and the live run per project. */
  builder?: { status?: { state?: string; backend?: string; detail?: string } | null; backend?: BuilderBackend | null; runs?: BuilderRun[]; run?: Record<string, BuilderRunState> };
  /** Last check per integration id (`searxng`, `context7`, `ida-pro`, `rea`). Absent until one ran or the shell has none. */
  integrations?: { status: Record<string, IntegrationStatus> };
  workspaceChoices?: WorkspaceChoices;
  /** Valid reasoning effort levels per provider and model (`providerId -> modelId -> efforts[]`). */
  modelEfforts?: ModelEffortsMap;
  /** Current context window per provider and model (`providerId -> modelId -> tokens`). */
  modelContexts?: Record<string, Record<string, number | { contextTokens?: number | null; tokens?: number | null } | null>>;
  /** Declared max output tokens per provider and model (`providerId -> modelId -> tokens`). */
  modelMaxOutputs?: Record<string, Record<string, number | { maxOutputTokens?: number | null; tokens?: number | null } | null>>;
  /** Free models per provider and model (`providerId -> modelId -> free`). */
  modelFree?: ModelFreeMap;
  /** Effective route per provider and model (`providerId -> modelId -> "key" | "cli"`). */
  modelRoutes?: ModelRouteMap;
  /** Declared capabilities per provider and model (`providerId -> modelId -> caps`). */
  modelCaps?: ModelCapsMap;
  providers: Provider[];
  /** The saved default (`settings` table); empty when none was saved. */
  selectedProvider: string;
  selectedModel: string;
  keyringStatus: KeyringStatus;
  /** Presence of each integration/asset secret slot; `null` when the keyring could not be read. Never the secret. */
  secrets?: Record<string, boolean | null>;
  revision: number;
  appVersion: string;
  /** The full `git describe --tags --always` the package baked in (`v0.1.0-rc.5-2-g725bf07`); the installed build About shows. Absent in a snapshot from a shell without it. */
  buildTag?: string;
  /** The base tag the update feed compares against (`v0.1.0-rc.5`). Absent in a snapshot from a shell without it. */
  buildVersion?: string;
  dataDir: string;
  debugLogPath?: string;
  databasePath: string;
  schemaVersion: number | null;
  import: { status: string; text: string };
  notices: string[];
  catalog: { total: number; skipped: number; sections: string[]; kinds: string[] };
  assets: Asset[];
  /** Where the manifest's `file` names live (`<data dir>/examples`). */
  examplesDir: string;
  /** Loopback HTTP base URL (`/m/<token>`) served by the host for sandbox-safe media playback. */
  mediaBaseUrl?: string | null;
  panelState: PanelStateDoc;
  game?: Record<string, GameState>;
  /** False until the dock was ever changed: the host then treats a missing document as empty. */
  panelStored?: boolean;
  /** Real-time specialist runtime health published by `ada.runtime.health` / snapshot. */
  runtimeHealth?: RuntimeHealth[] | Record<string, RuntimeHealth>;
  /** Multi-account usage & quotas summary when supplied by the shell snapshot. */
  usage?: SnapshotUsage;
  /** The left sidebar's width and fold (`shell.layout`). */
  layoutState?: { leftWidth: number; leftCollapsed: boolean };
  projects: Project[];
  tasks: Task[];
  /**
   * Every installed plugin, as the rail reads it (`plugin-engine` P5). Absent in a snapshot from a
   * shell without the plugin store; the `plugins` host event carries the same list on change.
   */
  plugins?: PluginSummary[];
  /** The specialist reports of every project, newest first; the page filters by `projectId`. */
  analyses: Analysis[];
  /** The unknowns of every project; the page filters by `projectId` and orders them. */
  unknowns: Unknown[];
  choices: Choices;
  /** The settings document with the provider backend's selection in `provider` and `model`. */
  settings: SettingsDoc;
  /** False means the document is the defaults: nothing has been saved yet. */
  settingsStored: boolean;
  settingsChoices: SettingsChoices;
  /** The interface language the views should show for the saved language setting. */
  locale: Lang;
  /** Messages and events for at most one task. Null when none is open. */
  openTask: OpenTask | null;
  /**
   * QA capture hooks (`ADA_OPEN_TASK`, `ADA_PANEL`, `ADA_OPEN_ASSET`, `ADA_SCREEN`, `ADA_SETTINGS_GROUP`),
   * present only when one is set and valid. `screen` and `settingsGroup` are not validated by the shell:
   * the views accept or drop them; a normal start has no `dev` at all.
   * `skipSetup` (`ADA_SKIP_SETUP`) is read by the Setup gate, not applied once: it mounts the shell without writing `setupCompleted`.
   */
  dev?: { worldMode?: "video" | "mesh" | "panorama"; cloud?: boolean; studio?: boolean; studioBrief?: string; openTask?: string; panel?: string; openAsset?: string; screen?: string; settingsGroup?: string; skipSetup?: boolean; builderRequest?: string };
}

/**
 * The shell's answer to a write post (`ada.mutation`, sent after the fresh `ada.snapshot` when the
 * write worked). `error` is already readable; `field` names the draft key it belongs to.
 */
export type Mutation =
  | {
      ok: true;
      action: string;
      id: string;
      label: string;
      projectId: string | null;
      createdFolder: string | null;
      /** The file a command wrote (`ada.task.export`). */
      path?: string | null;
      /**
       * The person closed the host's dialog before choosing (`ada.settings.import`): nothing was
       * written. The legacy answered `null` and the card stayed as it was, with no error and no
       * confirmation, so this is neither a success worth announcing nor a failure.
       */
      cancelled?: boolean;
    }
  | { ok: false; action: string; error: string; field: string | null };

/** What the screen reports back to the shell with `host.post("ada.state", ...)`. */
export interface StateReport {
  screen: Screen;
  lang: Lang;
  projectName: string | null;
  taskTitle: string | null;
  visibleAssets: number;
  totalAssets: number;
  /**
   * The task on screen. Null when the chat screen is closed; the shell keeps its last id
   * until a task disappears or another one is opened.
   */
  openTaskId: string | null;
}

export interface BuilderBackend {
  state: "ready" | "missing" | "failed";
  name?: string; kind?: string; model?: string;
  configured: boolean; detected: unknown[]; error?: string | { message: string; code?: string };
}
/** One check of a persisted Builder round (`builder-checks-observability` contract). */
export interface BuilderRoundCheck {
  id: string;
  kind: string;
  title: string;
  required: boolean;
  passed: boolean;
  exitCode?: number | null;
  error?: string | null;
}

/** The persisted summary of one Builder check round (`builder-checks-observability` contract). */
export interface BuilderRound {
  round: number;
  passed: boolean;
  score?: number;
  threshold?: number;
  refinable?: boolean;
  stopReason?: string;
  artifacts?: string[];
  claims?: Claim[];
  unknowns?: AcceptanceUnknown[];
  checks?: BuilderRoundCheck[];
}

export interface BuilderRun {
  id: string; projectId: string; mode?: string; status: string;
  startedAt: number; endedAt?: number; error?: string | { code?: string; message?: string };
  rounds?: BuilderRound[];
}
export interface BuilderRunState {
  projectId?: string; run: BuilderRun | null;
  messages?: { seq: number; at: number; kind: string; text: string; level?: string; progress?: number; total?: number }[];
  calls?: { id: string; tool: string; status: string; startedAt: number; endedAt?: number; result?: string; error?: string }[];
  error?: string | { code?: string; message?: string };
}

/**
 * The four 9-slice insets of a generated asset, in pixels. The shell rounds them and keeps them at
 * zero or more (`ada-app/src/recipe.rs`, `inset`); the picture itself is never cut.
 */
export interface AssetSlice {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/**
 * How a generated asset was made, as its sidecar records it (`<project>/.ada/media/<id>.json`,
 * `ada-app/src/recipe.rs`). Every field is absent when the generation did not record it; the views
 * show `None` instead of inventing one.
 */
export interface AssetRecipe {
  presetId?: string;
  workflowId?: string;
  /** The seed the job used, as the legacy stores it: a decimal string. */
  seed?: string;
  prompt?: string;
  /** The assets that fed this one, oldest first. */
  sourceIds?: string[];
  parentId?: string;
  setId?: string;
  /** Only once the insets were reviewed; absent otherwise. */
  slice?: AssetSlice;
  /** A provider's licence, when the sidecar declares one beside the recipe. */
  licence?: string;
}

/**
 * An answer of `assets.recipe` (with `recipe` or `reason`) and of `assets.slice.set` (with `recipe`
 * or `error`). `assetId` is always the asset the shell resolved, never a path.
 */
export interface RecipeReply {
  projectId?: unknown;
  assetId?: string;
  recipe?: AssetRecipe;
  reason?: string;
  error?: string;
}

export interface LocalModelInfo {
  id: string;
  name: string;
}

export interface LocalToolEntry {
  found: boolean;
  version?: string;
  path?: string;
  installed?: boolean;
}

export interface LocalToolStatus {
  tools: {
    r2?: LocalToolEntry;
    r2pm?: LocalToolEntry;
    r2ai?: LocalToolEntry;
    decai?: LocalToolEntry;
  };
  commands?: Record<string, string>;
}

/** One prerequisite of a tooling recipe from `ada.tooling.status`. */
export interface ToolingPrerequisite {
  id: string;
  name: string;
  found: boolean;
  path?: string;
}

/** One manifest tool from `ada.tooling.status` (`ada-app` tooling manifest). */
export interface ToolingTool {
  id: string;
  title: string;
  purpose: string;
  group: string;
  installed: boolean;
  verified: boolean;
  version?: string;
  path?: string;
  privilege: "user" | "admin";
  installable: boolean;
  detail?: string;
  prerequisites?: ToolingPrerequisite[];
  /** Latest official version available (null when no source could be read). */
  latest?: string | null;
}

/** Progress carried by `ada.tooling.progress` for one tool or specialist install. */
export interface PhaseProgress {
  phase: string;
  detail: string;
}

/** The body of `ada.tooling.install` / `ada.tooling.verify` answers. */
export interface ToolingResult {
  id: string;
  ok: boolean;
  installed?: boolean;
  verified?: boolean;
  requiresAdmin?: boolean;
  command?: string;
  version?: string;
  path?: string;
  detail?: string;
  error?: string;
}

/** The body of an `ada.specialist.install` answer. */
export interface SpecialistInstallResult {
  runtime: string;
  ok: boolean;
  installed?: boolean;
  verified?: boolean;
  requiresAdmin?: boolean;
  command?: string;
  version?: string;
  path?: string;
  detail?: string;
  error?: string;
}

export interface ToolingActionNotice {
  detail?: string;
  command?: string;
}

export interface SpecialistQuotaNote {
  model?: string;
  reason: string;
}

export interface RuntimeHealth {
  runtime: string;
  label?: string;
  ready: boolean;
  installed?: boolean;
  cliInstalled?: boolean;
  verified?: boolean;
  signedIn?: boolean;
  version?: string;
  path?: string;
  account?: string;
  plan?: string;
  expiresAt?: number | string;
  lastWriteAt?: number;
  latencyMs?: number;
  models: string[];
  quota?: string;
  quotas?: SpecialistQuotaNote[];
  detail?: string;
  reason?: string;
  error?: string;
  checkedAt?: number;
}

export interface SpecialistAuthState {
  runtime: string;
  signedIn?: boolean;
  loggedIn?: boolean;
  inProgress?: boolean;
  account?: string;
  plan?: string;
  url?: string;
  code?: string;
  copied?: boolean;
  detail?: string;
  error?: string;
}

export interface FreeHealthTarget {
  id: string;
  label: string;
  provider: string;
  baseUrl?: string;
  model?: string;
  enabled: boolean;
  ok?: boolean;
  status: string;
  latencyMs?: number;
  detail?: string;
  error?: string;
  cooldownUntil?: number;
  checkedAt?: number;
}

export interface FreeHealthView {
  targets: FreeHealthTarget[];
}

export interface UsageAccount {
  id?: string;
  label?: string;
  provider: string;
  account?: string;
  plan?: string;
  balanceUsd?: number;
  costUsd?: number;
  tokensIn?: number;
  tokensOut?: number;
  requests?: number;
  error?: string;
}

export interface SnapshotUsage {
  accounts?: UsageAccount[];
  quotas?: unknown[];
}

export interface PluginTraceEntry {
  taskId?: string;
  pluginId: string;
  level?: string;
  event: string;
  message?: string;
  data?: Record<string, unknown>;
  ts: number;
}

/** How a background errand restarts after its process exits (`errands.rs`). */
export type ErrandRestart = "never" | "on-failure" | "always";

/** The state of a background errand as the shell reports it. */
export type ErrandStatus = "running" | "stopped" | "failed";

/** One background errand of a project, as `ada.errand.list` and the command answers carry it. */
export interface ErrandView {
  id: string;
  title: string;
  command: string;
  cwd: string;
  restart: ErrandRestart;
  everySeconds: number | null;
  createdAt: number;
  updatedAt: number;
  runs: number;
  pid: number | null;
  processStart: string | null;
  startedAt: number | null;
  lastExit: number | null;
  lastExitAt: number | null;
  status: ErrandStatus;
  logPath: string;
}

/** The answer of `ada.errand.list` (`requestId`, `ok`, and the project's errands). */
export interface ErrandListReply {
  requestId: number;
  ok: boolean;
  projectId?: string;
  errands?: ErrandView[];
  error?: string;
}

/** The answer of the errand control commands (`save`, `start`, `stop`, `restart`, `delete`). */
export interface ErrandReply {
  requestId: number;
  ok: boolean;
  errand?: ErrandView;
  error?: string;
}

/** The answer of `ada.errand.log`: output from the requested offset and the new cursor. */
export interface ErrandLogReply {
  requestId: number;
  ok: boolean;
  text?: string;
  offset?: number;
  size?: number;
  truncated?: boolean;
  running?: boolean;
  error?: string;
}

/** The spontaneous `ada.errand.changed` host event (start, stop, exit, restart or new output). */
export interface ErrandChangedEvent {
  projectId: string;
  id: string;
  status: ErrandStatus;
}
