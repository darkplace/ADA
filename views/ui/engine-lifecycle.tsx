import { host, Text, View } from "nsh";
import { snapshot, t } from "../store";
import type { EngineId } from "../types";
import { CommitField } from "./inputs";
import { ActionButton, fmt, fullTip, Tip } from "./kit";
import { Badge, Row } from "./surfaces";

const PHASES = {
  stopped: { label: "bu_stopped", tone: "neutral" },
  starting: { label: "integrations.local.state.starting", tone: "warning" },
  ready: { label: "common.ready", tone: "success" },
  error: { label: "integrations.local.state.error", tone: "bad" },
} as const;

export function EngineStatus(props: { id: EngineId }) {
  const status = () => snapshot().engineLifecycle?.[props.id];
  const phase = () => PHASES[status()?.state ?? "stopped"];
  const reason = () => status()?.reason;
  return (
    <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel={`engine-status-${props.id}`}>
      <Tip tip={reason() ? fullTip(reason()!) : undefined}>
        <Badge text={t(phase().label)} tone={phase().tone} />
      </Tip>
      <ActionButton
        small
        icon="CircleStop"
        label={t("panel.stop")}
        accessibilityLabel={`engine-stop-${props.id}`}
        disabled={status()?.startedByAda !== true || status()?.busy === true || status()?.state === "starting"}
        onPress={() => host.post("generate.engine.stop", { id: props.id })}
      />
    </View>
  );
}

const MAX_IDLE_MINUTES = 1440;
export const validIdleMinutes = (value: string): boolean =>
  /^\d+$/.test(value) && Number(value) >= 1 && Number(value) <= MAX_IDLE_MINUTES;
export const idleMinutesProblem = (): string => t("chat.enterNumber");

export function IdleStopField(props: {
  value: string;
  onCommit: (value: string) => void;
  onDraft?: (value: string) => void;
}) {
  return (
    <Row label={t("assets.gpu.idle")}>
      <View class="flex-row items-center gap-2">
        <CommitField
          label={t("assets.gpu.idle")}
          value={props.value}
          width="w-20"
          validate={(text) => validIdleMinutes(text) ? null : idleMinutesProblem()}
          onDraft={props.onDraft}
          onCommit={props.onCommit}
        />
        <Text class="text-xs text-muted-foreground">{fmt(t("assets.gpu.minutes"), { count: "" }).trim()}</Text>
      </View>
    </Row>
  );
}
