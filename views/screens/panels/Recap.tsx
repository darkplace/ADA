import { Clipboard, Scroll, Text, View, host, signal } from "nsh";
import { currentTask, eventsFor } from "../../chat";
import { ActionButton, IconButton, InfoHint, round } from "../../ui/kit";
import { fmtTokens, fmtUsd } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { onPanelLeave } from "../../panels";
import { selectedTaskId, t } from "../../store";
import { NoContext, payloadOf } from "./parts";
import { Metric, StateBadge } from "../../ui/surfaces";

type Generation = { status: "generating" | "ready" | "error"; output?: string; error?: string };
const generations = signal<Record<string, Generation>>({});
let connected = false;

function connectRecap(): void {
  if (connected) return;
  connected = true;
  host.on<{ taskId: string; output?: string; error?: string }>("ada.recap", (data) => {
    if (!data || typeof data.taskId !== "string") return;
    const error = data.error || (typeof data.output === "string" && data.output.trim() !== "" ? "" : t("main.error.recapEmpty"));
    generations.set({ ...generations(), [data.taskId]: error
      ? { status: "error", error, output: generations()[data.taskId]?.output }
      : { status: "ready", output: data.output } });
  });
}

function generateRecap(): void {
  const taskId = selectedTaskId();
  if (!taskId || generations()[taskId]?.status === "generating") return;
  const previous = generations()[taskId]?.output;
  generations.set({ ...generations(), [taskId]: { status: "generating", output: previous } });
  try {
    host.post("ada.recap.generate", { taskId });
  } catch (error) {
    generations.set({ ...generations(), [taskId]: { status: "error", error: String(error), output: previous } });
  }
}

/** True for a moment after Copy, so the person sees the recap went to the clipboard. */
const copied = signal(false);
onPanelLeave("task-recap", () => copied.set(false));

/** The model's recap, when the shell sends it: the newest `task.recap` event's `output`, as the legacy reads it. */
function recapText(taskId: string): string {
  const event = [...eventsFor(taskId)].reverse().find((row) => row.kind === "task.recap");
  const output = event === undefined ? undefined : payloadOf(event)?.output;
  return typeof output === "string" ? output : "";
}

async function copyRecap(text: string): Promise<void> {
  await Clipboard.writeText(text);
  copied.set(true);
}

/**
 * The legacy recap: its header, the four figures the task tracks (state, model, cost, tokens) and a
 * card with the recap itself, or the legacy prompt to generate one.
 */
export function Recap() {
  connectRecap();
  const task = () => currentTask();
  const generation = () => generations()[selectedTaskId() ?? ""];
  const text = () => generation()?.output ?? recapText(selectedTaskId() ?? "");
  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-2 p-2.5" accessibilityLabel="panel-body-recap">
      {task() === null ? (
        <NoContext icon="Sparkles" text={t("panel.openTask")} label="recap-empty" />
      ) : (
        <View class="gap-2" accessibilityLabel="recap-body">
          <View class="min-w-0 flex-row flex-wrap items-center gap-1.5 px-0.5">
            <Glyph name="Sparkles" size={GLYPH_SIZE.section} tone="primary" />
            <Text class="min-w-0 text-xs font-medium text-foreground">{t("panel.recap")}</Text>
            <InfoHint label={t("panel.recap")} text={t("task.recapHint")} />
          </View>
          <View class="flex-row flex-wrap gap-1.5">
            <Metric label={t("settings.state")} testId="recap-state">
              <StateBadge state={task()?.state ?? "pending"} text={t(`state.${task()?.state ?? "pending"}`)} />
            </Metric>
            <Metric label={t("task.model")} testId="recap-model">
              <Text class="line-clamp-1 min-w-0 text-sm font-semibold text-foreground">
                {[task()?.provider ?? "", task()?.model ?? ""].filter((part) => part !== "").join(" / ")}
              </Text>
            </Metric>
            <Metric label={t("task.cost")} testId="recap-cost">
              <Text class="text-sm font-semibold text-foreground">{fmtUsd(task()?.costUsd ?? 0)}</Text>
            </Metric>
            <Metric label={t("task.tokens")} testId="recap-tokens">
              <Text class="text-sm font-semibold text-foreground">{`${fmtTokens(task()?.tokensIn ?? 0)} / ${fmtTokens(task()?.tokensOut ?? 0)}`}</Text>
            </Metric>
          </View>
          <View class={`min-h-40 border border-border/80 bg-card ${round("card")}`} accessibilityLabel="recap-card">
            <View class="flex-row items-center justify-between gap-2 border-b border-border/60 px-2.5 py-1.5">
              <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("panel.recap")}</Text>
              {text() === "" ? null : (
                <IconButton
                  icon="Copy"
                  label="recap-copy"
                  hint={copied() ? t("notes.copied") : t("recap.copy")}
                  size={GLYPH_SIZE.badge}
                  onPress={() => void copyRecap(text())}
                />
              )}
            </View>
            {text() === "" ? (
              <View class="gap-2 p-2.5" accessibilityLabel="recap-empty-text">
                <Text class="text-xs text-muted-foreground">{t("task.recapEmpty")}</Text>
              </View>
            ) : (
              <Text accessibilityLabel="recap-text" class="p-2.5 text-sm leading-relaxed text-foreground">
                {text()}
              </Text>
            )}
          </View>
          <View class="gap-2" accessibilityLabel="recap-generation">
            <ActionButton icon="Sparkles" label={t("task.recapGenerate")} accessibilityLabel="recap-generate" disabled={generation()?.status === "generating"} onPress={generateRecap} />
            <Text accessibilityLabel="recap-generation-status" class="text-xs text-muted-foreground">
              {generation()?.status === "generating" ? t("task.recapGenerate") : generation()?.status === "error" ? `${t("tui.section.error")}: ${generation()?.error}` : ""}
            </Text>
          </View>
        </View>
      )}
    </Scroll>
  );
}
