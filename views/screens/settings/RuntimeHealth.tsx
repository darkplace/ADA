import { effect, signal, Text, untracked, View } from "nsh";
import { Input } from "nsh/base";
import {
  checkIntegration,
  integrationActionBusy,
  integrationActionResult,
  integrationChecking,
  integrationStatus,
  openModelsSettings,
  runIntegrationAction,
  saveSettings,
  settingStr,
  settings,
  snapshot,
  t,
} from "../../store";
import { localInferenceReady } from "../../setup";
import { refreshBuilderBackend } from "../../builder-backend";
import type { RuntimeHealth, ToolingTool } from "../../types";
import { CommitField, Switch } from "../../ui/inputs";
import { ActionButton, fmt, FOCUS, fullTip, IconButton, InfoHint, round, Tip } from "../../ui/kit";
import { Badge, ErrorBanner, Row, SectionCard } from "../../ui/surfaces";
import {
  cancelSpecialistAdmin,
  cancelToolingAdmin,
  confirmSpecialistAdmin,
  confirmToolingAdmin,
  fetchLocalModels,
  fetchRuntimeHealth,
  fetchToolingStatus,
  hasRecommendedTooling,
  installRecommendedTools,
  installSpecialist,
  installTooling,
  localModelIds,
  localModelsBusy,
  localModelsError,
  refreshLocalModelsIfStale,
  refreshRuntimeHealth,
  refreshToolingDetection,
  runSpecialistAuth,
  runtimeHealthBusy,
  runtimeHealthError,
  runtimeHealthMap,
  specialistAdmin,
  specialistAuthBusy,
  specialistAuthMap,
  specialistInstallBusy,
  specialistInstallError,
  specialistInstallInfo,
  specialistProgress,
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
  verifyTooling,
} from "../../wave4";

const claudeCodes = signal<Record<string, string>>({});

function formatLeft(ms: number | string | undefined): string {
  if (ms === undefined || ms === "") return t("runtime.notExposed");
  if (typeof ms === "string") return ms;
  const delta = ms - Date.now();
  if (delta <= 0) return t("runtime.expiredOnUse");
  const minutes = Math.ceil(delta / 60_000);
  if (minutes < 60) return fmt(t("runtime.inMinutes"), { minutes });
  const hours = Math.floor(minutes / 60);
  return fmt(t("runtime.inHours"), { hours, minutes: minutes % 60 });
}

function formatWhen(ms: number | undefined): string {
  return ms ? new Date(ms).toLocaleString() : t("runtime.notExposed");
}

function RuntimeMeta(props: { label: string; value: string; mono?: boolean }) {
  return (
    <Tip tip={fullTip(`${props.label}: ${props.value}`)} class="min-w-44 max-w-full flex-1">
      <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
        <Text class="shrink-0 whitespace-nowrap text-xs text-muted-foreground">{`${props.label}:`}</Text>
        <Text class={`line-clamp-1 min-w-0 flex-1 text-xs text-foreground ${props.mono === true ? "font-mono" : ""}`}>
          {props.value}
        </Text>
      </View>
    </Tip>
  );
}

function RuntimeRow(props: { runtime: string; health: RuntimeHealth | undefined; label: string }) {
  const rt = props.runtime;
  const h = () => props.health;
  const busy = () => runtimeHealthBusy()[rt] === true || runtimeHealthBusy().all === true;
  const authBusy = () => specialistAuthBusy()[rt] === true;
  const auth = () => specialistAuthMap()[rt];
  const reconnect = rt === "agy";
  const installBusy = () => specialistInstallBusy()[rt] === true;
  const installError = () => specialistInstallError()[rt];
  const installInfo = () => specialistInstallInfo()[rt];
  const admin = () => specialistAdmin()[rt];
  const progress = () => specialistProgress()[rt];
  const installedState = (): boolean | undefined => {
    const health = h();
    if (health !== undefined) {
      if (typeof health.installed === "boolean") return health.installed;
      if (typeof health.cliInstalled === "boolean") return health.cliInstalled;
    }
    const info = installInfo();
    if (info !== undefined && typeof info.installed === "boolean") return info.installed;
    return undefined;
  };
  const verifiedState = (): boolean | undefined => {
    const health = h();
    if (health !== undefined && typeof health.verified === "boolean") return health.verified;
    const info = installInfo();
    if (info !== undefined && typeof info.verified === "boolean") return info.verified;
    return undefined;
  };
  const installed = (): boolean => installedState() === true;
  const verified = (): boolean => verifiedState() ?? installed();
  const ready = (): boolean => installed() && verified();
  const installAction = (): "install" | "reinstall" | null => {
    if (installed() && verified()) return null;
    if (installed()) return "reinstall";
    return installedState() === false ? "install" : null;
  };
  const versionText = (): string | undefined => h()?.version ?? installInfo()?.version;
  const pathText = (): string | undefined => h()?.path ?? installInfo()?.path;

  const account = () =>
    h()?.account ??
    auth()?.account ??
    (rt === "agy" ? t("runtime.googleSession") : rt === "codex" ? t("runtime.chatgptSession") : t("runtime.noValue"));

  const sessionText = () => {
    const plan = h()?.plan ?? auth()?.plan;
    if (plan) return fmt(t("runtime.plan"), { plan });
    if (h()?.expiresAt !== undefined) return fmt(t("runtime.token"), { state: formatLeft(h()!.expiresAt) });
    return t("runtime.noValue");
  };

  const latencyText = () => (h()?.latencyMs !== undefined ? `${h()!.latencyMs} ms` : t("runtime.noValue"));

  /** A quota note about a missing or expired credential is not a plan quota to show. */
  const authQuotaError = (reason: string): boolean =>
    /expired|not signed in|not logged in|unauthori[sz]ed|authenticat|invalid (api )?key|no key|missing key/i.test(reason);

  const quotas = () => {
    const health = h();
    if (!health) return [];
    const list = health.quotas && health.quotas.length > 0
      ? health.quotas
      : health.quota
        ? [{ model: "", reason: health.quota }]
        : [];
    return list.filter((q) => !authQuotaError(q.reason));
  };

  const loggedIn = () => auth()?.signedIn ?? auth()?.loggedIn ?? h()?.signedIn ?? Boolean(h()?.account || h()?.plan);

  return (
    <View class="min-w-0 gap-2 border-t border-border px-4 py-3" accessibilityLabel={`runtime-card-${rt}`}>
      <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-2">
          <Text class="line-clamp-1 min-w-0 text-sm font-medium text-foreground">{h()?.label ?? props.label}</Text>
          {versionText() ? <Text class="shrink-0 font-mono text-xs text-muted-foreground">{`CLI ${versionText()!}`}</Text> : null}
          {h() ? (
            <Badge
              text={!ready() ? t("runtime.notReady") : h()!.error ? t("runtime.attention") : t("runtime.ready")}
              tone={!ready() ? "warning" : h()!.error ? "info" : "success"}
            />
          ) : (
            <Badge text={t("runtime.checking")} tone="neutral" />
          )}
          {installBusy() ? <Text class="text-xs text-muted-foreground">{t("integrations.local.working")}</Text> : null}
        </View>
        <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
          {installAction() === "install" ? (
            <ActionButton
              small
              icon="Download"
              label={t("settings.malwareLab.step.install")}
              accessibilityLabel={`runtime-install-${rt}`}
              disabled={busy() || authBusy() || installBusy()}
              onPress={() => installSpecialist(rt)}
            />
          ) : installAction() === "reinstall" ? (
            <ActionButton
              small
              icon="Wrench"
              label={t("tooling.reinstall")}
              accessibilityLabel={`runtime-reinstall-${rt}`}
              disabled={busy() || authBusy() || installBusy()}
              onPress={() => installSpecialist(rt)}
            />
          ) : null}
          <ActionButton
            small
            icon="Activity"
            label={t("runtime.test")}
            accessibilityLabel={`runtime-test-${rt}`}
            disabled={busy()}
            onPress={() => fetchRuntimeHealth(rt)}
          />
          <IconButton
            icon={reconnect && !loggedIn() ? "LogIn" : "RefreshCw"}
            label={`runtime-refresh-${rt}`}
            hint={!reconnect ? t("runtime.refresh") : loggedIn() ? t("runtime.reconnect") : t("runtime.signIn")}
            disabled={busy()}
            onPress={() => refreshRuntimeHealth(rt)}
          />
          {reconnect ? <InfoHint label={t("runtime.reconnect")} text={t("runtime.agyHint")} /> : null}
          {loggedIn() ? (
            <IconButton
              icon="LogOut"
              label={`runtime-logout-${rt}`}
              hint={t("runtime.signOut")}
              disabled={authBusy() || busy() || installBusy()}
              onPress={() => runSpecialistAuth(rt, "logout")}
            />
          ) : (
            <ActionButton
              small
              icon="LogIn"
              label={t("runtime.signIn")}
              accessibilityLabel={`runtime-login-${rt}`}
              disabled={authBusy() || busy() || installBusy()}
              onPress={() => runSpecialistAuth(rt, "login")}
            />
          )}
        </View>
      </View>

      {h() ? (
        <View class="min-w-0 gap-1.5">
          <View class="min-w-0 flex-row flex-wrap items-center gap-x-6 gap-y-1">
            <RuntimeMeta label={t("runtime.account")} value={account()} />
            <RuntimeMeta label={t("runtime.session")} value={sessionText()} />
            <RuntimeMeta label={t("runtime.checkLabel")} value={latencyText()} mono />
            {pathText() ? (
              <Tip tip={fullTip(pathText()!)} class="min-w-0 flex-1">
                <Text class="line-clamp-1 min-w-0 font-mono text-xs text-muted-foreground">{pathText()!}</Text>
              </Tip>
            ) : null}
          </View>
          {h()!.models.length > 0 ? (
            <View class="flex-row flex-wrap gap-1">
              {h()!.models.slice(0, 4).map((m) => (
                <Badge text={m} />
              ))}
            </View>
          ) : null}
          {h()!.reason ? (
            <Text class={`text-xs ${ready() ? "text-muted-foreground" : "text-warning"}`}>
              {rt === "codex" && /not logged in/i.test(h()!.reason!) ? t("runtime.codexNotSignedIn") : h()!.reason!}
            </Text>
          ) : null}
          {h()!.detail && h()!.detail !== h()!.reason ? (
            <Text class="text-xs text-muted-foreground">{h()!.detail!}</Text>
          ) : null}
          {h()!.error ? <Text class="text-xs text-destructive">{h()!.error!}</Text> : null}
          {loggedIn() ? quotas().map((q) => (
            <Text class="text-xs text-warning">
              {q.model ? `${q.model} · ${q.reason}` : fmt(t("runtime.lastQuota"), { quota: q.reason })}
            </Text>
          )) : null}
        </View>
      ) : (
        <Text class="text-xs text-muted-foreground">{t("runtime.checking")}</Text>
      )}

      {installError() ? <ErrorBanner compact label={`runtime-install-error-${rt}`} text={installError()!} /> : null}
      {progress() ? (
        <View class="min-w-0 gap-1" accessibilityLabel={`runtime-progress-${rt}`}>
          <Badge
            label={`runtime-progress-phase-${rt}`}
            text={toolingPhaseLabel(progress()!.phase)}
            tone="info"
          />
          <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{progress()!.detail}</Text>
        </View>
      ) : null}
      {admin() ? (
        <View class="min-w-0 gap-1.5 border-t border-border/50 pt-2" accessibilityLabel={`runtime-install-admin-${rt}`}>
          <Text class="text-xs font-medium text-warning">{t("chat.elevationTitle")}</Text>
          <Text class="text-xs text-muted-foreground">{t("chat.permissionReason.elevated")}</Text>
          <Tip tip={fullTip(admin()!.command)} class="min-w-0">
            <Text class="line-clamp-1 min-w-0 font-mono text-xs text-foreground">{admin()!.command}</Text>
          </Tip>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <ActionButton
              small
              primary
              icon="Download"
              label={t("settings.malwareLab.step.install")}
              accessibilityLabel={`runtime-install-confirm-${rt}`}
              disabled={installBusy() || busy()}
              onPress={() => confirmSpecialistAdmin(rt)}
            />
            <ActionButton
              small
              label={t("common.cancel")}
              accessibilityLabel={`runtime-install-cancel-${rt}`}
              disabled={installBusy()}
              onPress={() => cancelSpecialistAdmin(rt)}
            />
          </View>
        </View>
      ) : null}
      {installInfo()?.ok === true && installInfo()?.detail ? (
        <Text class="text-xs text-muted-foreground">{installInfo()!.detail!}</Text>
      ) : null}

      {auth()?.inProgress ? (
        <View class="gap-1.5 border-t border-border/50 pt-2" accessibilityLabel={`runtime-auth-flow-${rt}`}>
          {auth()!.url ? (
            <View class="gap-1">
              <Text class="font-mono text-xs text-muted-foreground">{auth()!.url!}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                <ActionButton
                  small
                  icon="Copy"
                  label={auth()!.copied ? t("setup.codex.copied") : t("setup.codex.copyLink")}
                  accessibilityLabel={`runtime-copy-link-${rt}`}
                  onPress={() => runSpecialistAuth(rt, "copyLogin")}
                />
              </View>
            </View>
          ) : (
            <Text class="text-xs text-muted-foreground">{t("setup.codex.waiting")}</Text>
          )}
          {auth()!.code ? (
            <Text class="font-mono text-xs text-foreground">{`${t("setup.codex.code")}: ${auth()!.code}`}</Text>
          ) : null}
          {rt === "claude" ? (
            <View class="flex-row items-center gap-1.5">
              <Input
                accessibilityLabel={`runtime-claude-code-${rt}`}
                value={claudeCodes()[rt] ?? ""}
                onChange={(e) => claudeCodes.set({ ...claudeCodes(), [rt]: e.value })}
                placeholder={t("setup.claude.code")}
                class={`h-8 min-w-0 flex-1 border border-border bg-background px-2 text-xs text-foreground ${FOCUS} ${round("control")}`}
              />
              <ActionButton
                small
                label={t("setup.claude.submit")}
                accessibilityLabel={`runtime-claude-submit-${rt}`}
                disabled={authBusy() || (claudeCodes()[rt] ?? "").trim().length < 4}
                onPress={() => {
                  const code = (claudeCodes()[rt] ?? "").trim();
                  if (!code) return;
                  runSpecialistAuth(rt, "login", { code });
                  claudeCodes.set({ ...claudeCodes(), [rt]: "" });
                }}
              />
            </View>
          ) : null}
        </View>
      ) : null}

      {auth()?.detail ? <Text class="text-xs text-muted-foreground">{auth()!.detail!}</Text> : null}
      {auth()?.error ? <Text class="text-xs text-destructive">{auth()!.error!}</Text> : null}
    </View>
  );
}

export function RuntimeHealthPanel(props: { runtimes: string[]; title?: string; info?: string }) {
  const choices = () => snapshot().workspaceChoices?.runtimes ?? [];
  const labelFor = (rt: string) => choices().find((r) => r.id === rt)?.label ?? rt;

  effect(() => {
    const list = props.runtimes;
    untracked(() => {
      for (const rt of list) {
        if (!runtimeHealthMap()[rt] && !runtimeHealthBusy()[rt]) {
          fetchRuntimeHealth(rt);
        }
      }
    });
  });

  const allHealth = () =>
    props.runtimes
      .map((rt) => runtimeHealthMap()[rt])
      .filter((h): h is RuntimeHealth => h !== undefined);

  const latestCheck = () => {
    const timestamps = allHealth().map((h) => h.checkedAt ?? 0).filter((n) => n > 0);
    return timestamps.length > 0 ? Math.max(...timestamps) : undefined;
  };

  return (
    <View class="min-w-0" accessibilityLabel="runtime-health-panel">
      <SectionCard
        title={props.title ?? t("runtime.checkLabel")}
        info={props.info}
        action={
          <ActionButton
            small
            icon="RefreshCw"
            label={t("runtime.checkAll")}
            accessibilityLabel="runtime-check-all"
            disabled={runtimeHealthBusy().all === true}
            onPress={() => refreshRuntimeHealth()}
          />
        }
      >
        {runtimeHealthError() ? (
          <View class="px-4 pt-3">
            <ErrorBanner text={runtimeHealthError()!} compact />
          </View>
        ) : null}
        <View class="min-w-0">
          {props.runtimes.map((rt) => (
            <RuntimeRow runtime={rt} health={runtimeHealthMap()[rt]} label={labelFor(rt)} />
          ))}
        </View>
        {latestCheck() !== undefined ? (
          <View class="border-t border-border px-4 py-2">
            <Text class="font-mono text-xs text-muted-foreground">
              {fmt(t("runtime.lastCheck"), { date: formatWhen(latestCheck()) })}
            </Text>
          </View>
        ) : null}
      </SectionCard>
    </View>
  );
}

function normalizeToolingGroup(raw: string): string {
  const value = raw.trim().toLowerCase();
  if (["research", "search", "investigation", "investigacion", "investigación", "busqueda", "búsqueda", "osint"].includes(value)) {
    return "research";
  }
  if (["specialists", "specialist", "runtimes", "runtime", "agents", "cli"].includes(value)) {
    return "specialists";
  }
  if (["analysis", "analisis", "análisis", "radare2", "r2", "reverse", "reversing", "tools", "tooling"].includes(value)) {
    return "analysis";
  }
  return value || "analysis";
}

function toolingGroupTitle(group: string, raw: string): string {
  if (group === "analysis") return t("plugins.config.group.analysis");
  if (group === "research") return t("research.title");
  if (group === "specialists") return t("setup.specialist");
  return raw.trim() || t("plugins.config.group.analysis");
}

function toolingGroupDescription(group: string): string {
  if (group === "analysis") return t("settings.help.localBoost");
  if (group === "research") return t("research.detail");
  if (group === "specialists") return t("setup.info.specialist");
  return "";
}

function fallbackTools(): ToolingTool[] {
  return [
    {
      id: "r2",
      title: t("integrations.local.r2"),
      purpose: "",
      group: "analysis",
      installed: false,
      verified: false,
      privilege: "user",
      installable: false,
    },
    {
      id: "r2ai",
      title: "r2ai",
      purpose: "",
      group: "analysis",
      installed: false,
      verified: false,
      privilege: "user",
      installable: false,
    },
    {
      id: "decai",
      title: "decai",
      purpose: "",
      group: "analysis",
      installed: false,
      verified: false,
      privilege: "user",
      installable: false,
    },
  ];
}

function ToolingRow(props: { tool: ToolingTool }) {
  const tool = () => props.tool;
  const id = () => tool().id;
  const rowBusy = () => toolingActionBusy()[id()] === true;
  const locked = () => rowBusy() || toolingRecommendedBusy();
  const error = () => toolingActionError()[id()];
  const detail = () => toolingActionDetail()[id()];
  const admin = () => toolingAdmin()[id()];
  const progress = () => toolingProgress()[id()];
  const installed = () => tool().installed === true;
  const verified = () => installed() && tool().verified === true;
  const ready = () => installed() && verified();
  const broken = () => installed() && !verified();
  const stateText = () =>
    ready() ? t("common.ready") : broken() ? t("common.notReady") : tool().installable ? t("setup.needsYou") : t("tooling.notInstallable");
  const stateTone = () => (ready() ? "success" : "warning");
  const prerequisites = () => tool().prerequisites ?? [];

  return (
    <View class="min-w-0 gap-1.5 border-t border-border px-4 py-2.5" accessibilityLabel={`resource-row-${id()}`}>
      <View class="min-w-0 flex-row flex-wrap items-start justify-between gap-2">
        <View class="min-w-0 flex-1 gap-0.5">
          <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
            <Text class="line-clamp-1 min-w-0 text-xs font-medium text-foreground">{tool().title}</Text>
            <Badge label={`tooling-state-${id()}`} text={stateText()} tone={stateTone()} />
            {tool().version ? (
              <Text class="shrink-0 font-mono text-xs text-muted-foreground">{`CLI ${tool().version!}`}</Text>
            ) : null}
            {tool().privilege === "admin" ? (
              <Text class="text-xs text-muted-foreground">{t("chat.permissionReason.elevated")}</Text>
            ) : null}
          </View>
          {tool().purpose ? <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{tool().purpose}</Text> : null}
          {tool().path ? (
            <Tip tip={fullTip(tool().path!)} class="min-w-0">
              <Text class="line-clamp-1 min-w-0 font-mono text-xs text-muted-foreground">{tool().path!}</Text>
            </Tip>
          ) : null}
          {tool().detail ? <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{tool().detail!}</Text> : null}
          {prerequisites().length > 0 ? (
            <View class="min-w-0 gap-1" accessibilityLabel={`tooling-prerequisites-${id()}`}>
              {prerequisites().map((req) => (
                <View
                  class="min-w-0 flex-row flex-wrap items-center gap-1.5"
                  accessibilityLabel={`tooling-prerequisite-${id()}-${req.id}`}
                >
                  <Badge text={req.found ? t("common.ready") : t("setup.needsYou")} tone={req.found ? "success" : "warning"} />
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
        </View>
        <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
          {ready() ? null : broken() ? (
            <ActionButton
              small
              icon="Wrench"
              label={t("tooling.reinstall")}
              accessibilityLabel={`tooling-reinstall-${id()}`}
              disabled={locked() || !tool().installable}
              hint={!tool().installable ? t("tooling.notInstallable") : undefined}
              onPress={() => installTooling(id())}
            />
          ) : (
            <ActionButton
              small
              icon="Download"
              label={t("settings.malwareLab.step.install")}
              accessibilityLabel={`tooling-install-${id()}`}
              disabled={locked() || !tool().installable}
              hint={!tool().installable ? t("tooling.notInstallable") : undefined}
              onPress={() => installTooling(id())}
            />
          )}
          <ActionButton
            small
            icon="ShieldCheck"
            label={t("runtime.checkLabel")}
            accessibilityLabel={`tooling-verify-${id()}`}
            disabled={locked() || !toolingStatusLoaded()}
            onPress={() => verifyTooling(id())}
          />
        </View>
      </View>
      {rowBusy() ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel={`tooling-busy-${id()}`}>
          {t("integrations.local.working")}
        </Text>
      ) : null}
      {progress() ? (
        <View class="min-w-0 gap-1" accessibilityLabel={`tooling-progress-${id()}`}>
          <Badge
            label={`tooling-progress-phase-${id()}`}
            text={toolingPhaseLabel(progress()!.phase)}
            tone="info"
          />
          <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{progress()!.detail}</Text>
        </View>
      ) : null}
      {error() ? <ErrorBanner compact label={`tooling-error-${id()}`} text={error()!} /> : null}
      {detail() && detail() !== tool().detail && !error() ? (
        <Text class="text-xs text-muted-foreground">{detail()!}</Text>
      ) : null}
      {admin() ? (
        <View class="min-w-0 gap-1.5 border-t border-border/50 pt-2" accessibilityLabel={`tooling-admin-${id()}`}>
          <Text class="text-xs font-medium text-warning">{t("chat.elevationTitle")}</Text>
          <Text class="text-xs text-muted-foreground">{t("chat.permissionReason.elevated")}</Text>
          <Tip tip={fullTip(admin()!.command)} class="min-w-0">
            <Text class="line-clamp-1 min-w-0 font-mono text-xs text-foreground">{admin()!.command}</Text>
          </Tip>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <ActionButton
              small
              primary
              icon="Download"
              label={t("settings.malwareLab.step.install")}
              accessibilityLabel={`tooling-confirm-${id()}`}
              disabled={rowBusy()}
              onPress={() => confirmToolingAdmin(id())}
            />
            <ActionButton
              small
              label={t("common.cancel")}
              accessibilityLabel={`tooling-cancel-${id()}`}
              onPress={() => cancelToolingAdmin(id())}
            />
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function ResourceCatalog() {
  let firstLocalModels = true;
  effect(() => {
    const endpoint = settingStr("localEndpoint");
    const localModel = settingStr("localModel");
    const doc = settings();
    const providerModels = snapshot().providers.find((provider) => provider.id === "local")?.models ?? [];
    const revision = snapshot().revision;
    const modelsBusy = localModelsBusy();
    const statusLoaded = toolingStatusLoaded();
    const statusBusy = toolingStatusBusy();
    void endpoint;
    void localModel;
    void doc.localModels;
    void providerModels;
    void revision;
    void modelsBusy;
    void statusLoaded;
    void statusBusy;
    untracked(() => {
      if (!statusLoaded && !toolingStatusBusy()) fetchToolingStatus();
      if (firstLocalModels) {
        refreshLocalModelsIfStale(true);
        firstLocalModels = false;
      } else {
        refreshLocalModelsIfStale();
      }
    });
  });

  const research = () => integrationStatus("research");
  const models = () => localModelIds();
  const localReady = () => localInferenceReady(models());
  const runtimes = () => snapshot().workspaceChoices?.runtimes ?? [];
  const toolRows = (): ToolingTool[] => (toolingStatusLoaded() ? toolingTools() : fallbackTools());
  const grouped = () => {
    const order: string[] = [];
    const buckets = new Map<string, ToolingTool[]>();
    for (const tool of toolRows()) {
      const key = normalizeToolingGroup(tool.group);
      if (!buckets.has(key)) {
        buckets.set(key, []);
        order.push(key);
      }
      buckets.get(key)!.push(tool);
    }
    return order.map((key) => {
      const tools = buckets.get(key)!;
      return {
        key,
        title: toolingGroupTitle(key, tools[0]?.group ?? ""),
        description: toolingGroupDescription(key),
        tools,
      };
    });
  };
  const otherGroups = () => grouped().filter((group) => group.key !== "research" && group.key !== "specialists");
  const researchTools = () => grouped().find((group) => group.key === "research")?.tools ?? [];
  const specialistTools = () => grouped().find((group) => group.key === "specialists")?.tools ?? [];

  const refresh = () => {
    fetchToolingStatus();
    fetchLocalModels();
    checkIntegration("research");
    refreshToolingDetection();
    refreshBuilderBackend();
    refreshRuntimeHealth();
  };

  return (
    <SectionCard
      title={t("setup.resources")}
      icon="Boxes"
      info={t("settings.help.localBoost")}
      action={
        <View class="flex-row flex-wrap items-center gap-2">
          <ActionButton
            small
            primary
            icon="Download"
            label={`${t("settings.malwareLab.step.install")} ${t("models.recommended")}`}
            accessibilityLabel="resource-install-recommended"
            disabled={toolingRecommendedBusy() || toolingStatusBusy() || !hasRecommendedTooling()}
            onPress={installRecommendedTools}
          />
          <ActionButton
            small
            icon="RefreshCw"
            label={t("common.refresh")}
            accessibilityLabel="resource-catalog-refresh"
            disabled={toolingStatusBusy() || localModelsBusy() || toolingRecommendedBusy()}
            onPress={refresh}
          />
        </View>
      }
    >
      {toolingStatusError() ? (
        <View class="px-4 pt-3">
          <ErrorBanner label="tooling-status-error" text={toolingStatusError()!} compact />
        </View>
      ) : null}
      {toolingStatusBusy() && toolingTools().length === 0 ? (
        <View class="px-4 py-2">
          <Text class="text-xs text-muted-foreground">{t("runtime.checking")}</Text>
        </View>
      ) : null}
      {toolingRecommendedBusy() ? (
        <View class="px-4 py-2">
          <Text class="text-xs text-muted-foreground" accessibilityLabel="tooling-recommended-busy">
            {t("integrations.local.working")}
          </Text>
        </View>
      ) : null}

      {otherGroups().map((group) => (
        <View class="min-w-0" accessibilityLabel={`resource-group-${group.key}`}>
          <View class="min-w-0 gap-0.5 border-t border-border bg-muted/20 px-4 py-2">
            <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{group.title}</Text>
            {group.description ? <Text class="text-xs text-muted-foreground">{group.description}</Text> : null}
          </View>
          {group.tools.map((tool) => (
            <ToolingRow tool={tool} />
          ))}
        </View>
      ))}

      <View class="min-w-0" accessibilityLabel="resource-group-research">
        <View class="min-w-0 gap-0.5 border-t border-border bg-muted/20 px-4 py-2">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("research.title")}</Text>
          <Text class="text-xs text-muted-foreground">{t("research.detail")}</Text>
        </View>
        {researchTools().length > 0 ? (
          researchTools().map((tool) => <ToolingRow tool={tool} />)
        ) : (
          <View class="min-w-0 flex-row flex-wrap items-center gap-2 border-t border-border px-4 py-2.5" accessibilityLabel="resource-row-research">
            <Badge
              text={research()?.state === "ok" ? t("common.ready") : t("setup.needsYou")}
              tone={research()?.state === "ok" ? "success" : research()?.state === "failed" ? "bad" : "warning"}
            />
            <Text class="line-clamp-2 min-w-0 flex-1 text-xs text-muted-foreground">
              {research()?.detail || (research()?.state === "ok" ? t("research.detail") : t("research.needsSetup"))}
            </Text>
          </View>
        )}
      </View>

      <View class="min-w-0" accessibilityLabel="resource-group-specialists">
        <View class="min-w-0 gap-0.5 border-t border-border bg-muted/20 px-4 py-2">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("setup.specialist")}</Text>
          <Text class="text-xs text-muted-foreground">{t("setup.info.specialist")}</Text>
        </View>
        {specialistTools().length > 0 ? (
          specialistTools().map((tool) => <ToolingRow tool={tool} />)
        ) : (
          <View class="min-w-0 flex-row flex-wrap items-center gap-2 border-t border-border px-4 py-2.5" accessibilityLabel="resource-row-specialists">
            <Badge text={runtimes().length > 0 ? t("common.ready") : t("setup.needsYou")} tone={runtimes().length > 0 ? "success" : "warning"} />
            <Text class="line-clamp-2 min-w-0 flex-1 text-xs text-muted-foreground">
              {runtimes().map((runtime) => runtime.label ?? runtime.id).join(" · ") || t("setup.needsYou")}
            </Text>
          </View>
        )}
      </View>

      <View class="min-w-0" accessibilityLabel="resource-group-models">
        <View class="min-w-0 gap-0.5 border-t border-border bg-muted/20 px-4 py-2">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("models.models")}</Text>
          <Text class="text-xs text-muted-foreground">{t("integrations.local.title")}</Text>
        </View>
        <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2 border-t border-border px-4 py-2.5" accessibilityLabel="resource-row-models">
          <View class="min-w-0 flex-1 gap-1.5">
            <View class="min-w-0 flex-row flex-wrap items-center gap-2">
              <Badge label={`resource-models-state ${localReady() ? "ready" : "needs"}`} text={localReady() ? t("common.ready") : t("setup.needsYou")} tone={localReady() ? "success" : "warning"} />
              <Text class="line-clamp-1 min-w-0 text-xs text-muted-foreground" accessibilityLabel="resource-models-count">
                {fmt(t("providers.modelsCount"), { count: models().length })}
              </Text>
            </View>
            {models().length > 0 ? (
              <View class="min-w-0 flex-row flex-wrap gap-1" accessibilityLabel="resource-models-list">
                {models().map((model) => (
                  <Badge text={model} truncate />
                ))}
              </View>
            ) : null}
            {localModelsError() !== null ? (
              <Text class="line-clamp-2 min-w-0 text-xs text-destructive" accessibilityLabel="resource-models-detail">
                {localModelsError()!}
              </Text>
            ) : null}
          </View>
          <ActionButton
            small
            icon="ExternalLink"
            label={t("common.open")}
            accessibilityLabel="resource-open-models"
            onPress={openModelsSettings}
          />
        </View>
      </View>
    </SectionCard>
  );
}

export function ResearchPanel() {
  const integrations = () => (settings().integrations as Record<string, { enabled?: boolean; config?: Record<string, unknown> }> | undefined) ?? {};
  const research = () => integrations().research ?? { enabled: false, config: {} };
  const cfg = () => research().config ?? {};
  const st = () => integrationStatus("research");
  const checking = () => integrationChecking().includes("research");
  const actionBusy = () => integrationActionBusy().research;
  const actionResult = () => integrationActionResult().research;

  const saveResearch = (patch: { enabled?: boolean; config?: Record<string, unknown> }) => {
    const next = {
      ...research(),
      ...patch,
      config: { ...cfg(), ...(patch.config ?? {}) },
    };
    saveSettings({ integrations: { ...integrations(), research: next } });
  };

  return (
    <SectionCard
      title={t("research.title")}
      icon="Globe2"
      info={t("research.integration.description")}
      action={
        <View class="flex-row items-center gap-2">
          <Switch
            accessibilityLabel={t("research.title")}
            checked={research().enabled === true}
            onChange={(enabled) => saveResearch({ enabled })}
          />
        </View>
      }
    >
      <Row label={t("research.field.searxngUrl.label")} help={t("research.field.searxngUrl.hint")}>
        <CommitField
          label={t("research.field.searxngUrl.label")}
          value={typeof cfg().searxngUrl === "string" ? (cfg().searxngUrl as string) : ""}
          width="w-full max-w-72"
          onCommit={(searxngUrl) => saveResearch({ config: { searxngUrl } })}
        />
      </Row>
      <Row label={t("research.field.context7Key.label")} help={t("research.field.context7Key.hint")}>
        <CommitField
          label={t("research.field.context7Key.label")}
          value={typeof cfg().context7Key === "string" ? (cfg().context7Key as string) : ""}
          width="w-full max-w-72"
          onCommit={(context7Key) => saveResearch({ config: { context7Key } })}
        />
      </Row>
      <View class="flex-row flex-wrap items-center gap-2 border-t border-border px-4 py-3">
        <ActionButton
          small
          icon="RefreshCw"
          label={t("setup.checkAgain")}
          accessibilityLabel="research-check"
          disabled={checking()}
          onPress={() => checkIntegration("research")}
        />
        <ActionButton
          small
          icon="Download"
          label={t("research.action.install.label")}
          accessibilityLabel="research-install"
          disabled={Boolean(actionBusy())}
          onPress={() => runIntegrationAction("research", "install-searxng")}
        />
        <ActionButton
          small
          icon="RefreshCw"
          label={t("research.action.update.label")}
          accessibilityLabel="research-update"
          disabled={Boolean(actionBusy())}
          onPress={() => runIntegrationAction("research", "update-searxng")}
        />
        {st() ? (
          <Badge
            text={st()!.state === "ok" ? t("common.ready") : st()!.state}
            tone={st()!.state === "ok" ? "success" : st()!.state === "failed" ? "bad" : "warning"}
          />
        ) : null}
      </View>
      {st()?.detail ? <Text class="px-4 pb-2 text-xs text-muted-foreground">{st()!.detail!}</Text> : null}
      {actionResult()?.error ? <ErrorBanner text={actionResult()!.error!} compact /> : null}
      {actionResult()?.detail ? <Text class="px-4 pb-2 text-xs text-foreground">{actionResult()!.detail!}</Text> : null}
    </SectionCard>
  );
}
