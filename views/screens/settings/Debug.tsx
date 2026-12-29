import { Clipboard, effect, host, signal, untracked, View } from "nsh";
import { snapshot, t } from "../../store";
import { ActionButton } from "../../ui/kit";
import { Badge, Fact, Row, SectionCard, type BadgeTone } from "../../ui/surfaces";

type State = "not-checked" | "ready" | "missing" | "unreachable" | "failed" | "not-configured";

interface DebugReport {
  version: string;
  buildTag: string;
  states: {
    comfyui?: State;
    localEngine?: State;
  };
  tasks?: { total?: number; byState?: Record<string, number> };
}

const displayVersion = (raw: string | undefined): string => {
  const value = (raw ?? "").trim();
  if (value === "") return "—";
  return /^v/i.test(value) ? value : `v${value}`;
};

const shortCommit = (tag: string | undefined): string => {
  const value = (tag ?? "").trim();
  if (value === "") return "";
  const described = value.match(/-g([0-9a-f]{7,40})(?![0-9a-f])/i);
  if (described !== null) return described[1].slice(0, 12);
  if (/^[0-9a-f]{7,40}$/i.test(value)) return value.slice(0, 7);
  return "";
};

function StateBadge(props: { state?: State }) {
  const display = (): [string, BadgeTone] => {
    switch (props.state) {
      case "ready": return [t("common.ready"), "ok"];
      case "missing": return [t("builder.settings.unavailable"), "warn"];
      case "unreachable": return [t("assets.engineDown"), "bad"];
      case "failed": return [t("builder.failed"), "bad"];
      case "not-configured": return [t("motores.notReady"), "warn"];
      default: return [t("settings.updateNotChecked"), "neutral"];
    }
  };
  return <Badge text={display()[0]} tone={display()[1]} />;
}

export function Debug(props: { embedded?: boolean }) {
  const report = signal<DebugReport | null>(null);
  const busy = signal(false);
  const result = signal<"copied" | "error" | null>(null);

  async function load(copy: boolean): Promise<void> {
    if (busy()) return;
    busy.set(true);
    result.set(null);
    try {
      const current = await host.call<DebugReport>("ada.debug.report", null, { timeout: 5000 });
      report.set(current);
      if (copy) {
        await Clipboard.writeText(JSON.stringify(current, null, 2));
        result.set("copied");
      }
    } catch {
      result.set("error");
    } finally {
      busy.set(false);
    }
  }

  effect(() => untracked(() => { void load(false); }));
  const states = () => report()?.states;
  const comfyui = () => states()?.comfyui;
  const commit = () => shortCommit(report()?.buildTag || snapshot().buildTag);
  const localModel = () => {
    const local = snapshot().providers.find((provider) => provider.id === "local");
    if (local === undefined) return "";
    const configured = (local.defaultModel ?? "").trim();
    if (configured !== "") return configured;
    return (local.models ?? []).map((model) => model.trim()).find((model) => model !== "") ?? "";
  };
  const count = (available: number, total: number): string => `${available} / ${total}`;
  const agentCount = () => {
    const detection = snapshot().detection ?? null;
    if (detection === null) return "—";
    const agents = detection.agents ?? [];
    return count(agents.filter((agent) => agent.detected === true).length, agents.length);
  };
  const toolCount = () => {
    const detection = snapshot().detection ?? null;
    if (detection === null) return "—";
    const toolchains = detection.toolchains ?? [];
    const engines = detection.engines ?? [];
    const available =
      toolchains.filter((toolchain) => toolchain.found === true).length +
      engines.filter((engine) => engine.ready === true).length;
    return count(available, toolchains.length + engines.length);
  };
  const taskCount = () => {
    const total = report()?.tasks?.total;
    return typeof total === "number" ? String(total) : "—";
  };
  const actions = (
    <View class="flex-row flex-wrap items-center gap-2">
      {result() === "copied" ? <Badge text={t("notes.copied")} tone="ok" /> : null}
      {result() === "error" ? <Badge text={t("tui.section.error")} tone="bad" /> : null}
      <ActionButton icon="RefreshCw" label={t("common.refresh")} disabled={busy()} onPress={() => void load(false)} />
      <ActionButton icon="Copy" label={t("debug.copyReport")} disabled={busy()} onPress={() => void load(true)} />
    </View>
  );

  const rows = (
    <>
      <Fact label={t("settings.version")} value={displayVersion(report()?.version ?? snapshot().appVersion)} mono />
      {commit() === "" ? null : <Fact label={t("debug.commit")} value={commit()} mono />}
      <Fact label={t("settings.shortcuts.group.tasks")} value={taskCount()} mono />
      <Fact label={t("builder.settings.agents")} value={agentCount()} mono />
      <Fact label={t("builder.settings.tools")} value={toolCount()} mono />
      <Row label={t("debug.localEngine")}>
        <StateBadge state={states()?.localEngine} />
        {localModel() === "" ? null : <Badge text={localModel()} tone="neutral" truncate />}
      </Row>
      {comfyui() === undefined || comfyui() === "not-configured" ? null : (
        <Row label="ComfyUI"><StateBadge state={comfyui()} /></Row>
      )}
      <Fact label={t("debug.logFile")} value={snapshot().debugLogPath ?? "—"} mono />
    </>
  );

  if (props.embedded === true) {
    return (
      <View class="min-w-0" accessibilityLabel="debug-embedded">
        <View class="flex-row flex-wrap items-center justify-end gap-2 border-b border-border/50 px-5 py-3">
          {actions}
        </View>
        {rows}
      </View>
    );
  }

  return (
    <SectionCard title={t("secDebug")} icon="Bug" action={actions}>
      {rows}
    </SectionCard>
  );
}
