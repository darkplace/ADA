import { host, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { selectedProject, snapshot, t } from "../../store";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, round } from "../../ui/kit";
import { Badge, EmptyState } from "../../ui/surfaces";

const levels = signal<Record<string, string>>({});

export function Game() {
  const projectId = () => selectedProject()?.id ?? "";
  const level = () => levels()[projectId()] ?? "";
  const state = () => snapshot().game?.[projectId()];
  const status = () => state()?.status ?? "idle";
  const busy = () => status() === "choosing" || status() === "playing" || status() === "exporting";
  const canStart = () => !busy() && level().trim().length > 0;
  const statusLabel = () => {
    switch (status()) {
      case "choosing": return t("state.waiting");
      case "playing":
      case "exporting": return t("trace.running");
      case "exported": return t("state.done");
      case "error": return t("tui.section.error");
      default: return canStart() ? t("common.ready") : t("common.notReady");
    }
  };
  const error = () => {
    const current = state();
    return current?.status === "error" ? current.error : null;
  };
  const exportDir = () => {
    const current = state();
    return current?.status === "exported" ? current.dir : null;
  };

  function start(action: "game.play" | "game.pickExport") {
    if (!canStart() || !projectId()) return;
    const data = { projectId: projectId(), level: level() };
    if (action === "game.play") host.post(action, data);
    else host.post(action, { ...data, title: t("task.export") });
  }

  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="p-3" accessibilityLabel="panel-body-game">
      {selectedProject() === null ? (
        <EmptyState icon="Target" text={t("builder.noProject")} />
      ) : !selectedProject()?.folder.trim() ? (
        <EmptyState icon="Target" text={t("panel.work")} />
      ) : (
        <View class="gap-3">
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">{t("main.target.file")}</Text>
            <Input
              accessibilityLabel={t("main.target.file")}
              class={`h-9 w-full border border-border/80 bg-input px-2.5 font-mono text-sm text-foreground hover:border-ring/70 ${FOCUS} ${DISABLED} ${round("control")}`}
              placeholder="level.json"
              value={level()}
              disabled={busy()}
              onChange={(event) => levels.set({ ...levels(), [projectId()]: event.value })}
            />
          </View>
          <ActionToolbar class="flex-row flex-wrap items-center gap-2">
            <ActionToolbarGroup class="flex-row flex-wrap items-center gap-2">
              <ActionButton label={t("builder.play")} primary disabled={!canStart()} onPress={() => start("game.play")} />
              <ActionButton label={t("task.export")} disabled={!canStart()} onPress={() => start("game.pickExport")} />
            </ActionToolbarGroup>
          </ActionToolbar>
          <View class="min-w-0 flex-row flex-wrap items-center gap-2">
            <Text class="shrink-0 text-xs text-muted-foreground">{t("builder.status")}</Text>
            <Badge tone={status() === "error" ? "bad" : status() === "exported" ? "ok" : busy() ? "info" : "neutral"} text={statusLabel()} />
          </View>
          {error() === null ? null : <Text class="text-sm text-destructive">{error()}</Text>}
          {exportDir() === null ? null : <Text class="font-mono text-xs text-muted-foreground">{exportDir()}</Text>}
        </View>
      )}
    </Scroll>
  );
}
