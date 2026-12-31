import { Text, View } from "nsh";
import type { Row } from "../../chat";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { t } from "../../store";
import { round } from "../../ui/kit";
import { Badge, ErrorBanner } from "../../ui/surfaces";

/*
  The persisted `jev_route` / `jev_review` tool row drawn as an advisory card. Jev advises and the
  card says so: it never edits, approves or replaces the gate or the person's decision, so it
  carries no approve, reject, edit or apply control. A failed consultation shows its real error and
  invents no advice.
*/

interface Probability {
  label: string;
  value: number;
}

interface JevAdvice {
  mode: string;
  recommendation: string;
  verdict: string;
  confidence: number | null;
  probabilities: Probability[];
  provider: string;
  model: string;
  error: string;
  failed: boolean;
  running: boolean;
}

function parsePayload(body: string): Record<string, unknown> {
  const trimmed = body.trim();
  if (!trimmed.startsWith("{")) return {};
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    return parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

function parseProbabilities(value: unknown): Probability[] {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return [];
  return Object.entries(value as Record<string, unknown>)
    .filter((entry): entry is [string, number] => typeof entry[1] === "number" && Number.isFinite(entry[1]))
    .map(([label, probability]) => ({ label, value: probability }));
}

function readAdvice(row: Row): JevAdvice {
  const payload = parsePayload(row.body);
  const str = (key: string): string => (typeof payload[key] === "string" ? (payload[key] as string) : "");
  const status = row.tool?.status ?? "";
  const raw = row.body.trim();
  const payloadError = str("error");
  const running = status === "started" && raw === "";
  const failedStatus = status === "failed" || status === "denied" || status === "cancelled";
  const error = payloadError !== "" ? payloadError : failedStatus && !raw.startsWith("{") ? raw : "";
  const confidence =
    typeof payload.confidence === "number" && Number.isFinite(payload.confidence) ? (payload.confidence as number) : null;
  return {
    mode: str("mode"),
    recommendation: str("recommendation"),
    verdict: str("verdict"),
    confidence,
    probabilities: parseProbabilities(payload.probabilities),
    provider: str("provider"),
    model: str("model"),
    error,
    failed: !running && (payload.ok === false || payloadError !== "" || failedStatus),
    running,
  };
}

function percent(value: number): string {
  const ratio = value <= 1 ? value * 100 : value;
  return `${Math.round(Math.max(0, Math.min(100, ratio)))}%`;
}

function modeLabel(mode: string): string {
  return mode === "route" ? t("jev.route") : mode === "review" ? t("jev.review") : mode;
}

function verdictLabel(verdict: string): string {
  return verdict === "pass"
    ? t("jev.verdict.pass")
    : verdict === "revise"
      ? t("jev.verdict.revise")
      : verdict === "block"
        ? t("jev.verdict.block")
        : verdict;
}

function AdviceLine(props: { label: string; value: string; mono?: boolean }) {
  return (
    <View class="flex-row items-baseline justify-between gap-3">
      <Text class="shrink-0 text-xs text-muted-foreground">{props.label}</Text>
      <Text
        class={`min-w-0 flex-1 text-end text-xs ${props.mono === true ? "font-mono" : "font-medium"} tabular-nums text-foreground`}
      >
        {props.value}
      </Text>
    </View>
  );
}

/** Advisory card of one Jev consultation (`jev_route` / `jev_review`). */
export function JevAdviceView(props: { row: () => Row }) {
  const advice = (): JevAdvice => readAdvice(props.row());
  const id = (): string => props.row().tool?.callId || props.row().id;
  const hasAdvice = (): boolean => {
    const value = advice();
    return value.recommendation !== "" || value.verdict !== "" || value.probabilities.length > 0;
  };
  return (
    <View
      class={`min-w-0 w-full max-w-3xl gap-2 border border-border bg-card px-3 py-2 ${round("card")}`}
      accessibilityLabel={`jev-advice ${id()}`}
    >
      <View class="flex-row flex-wrap items-center gap-2">
        <Glyph name="Sparkles" size={GLYPH_SIZE.badge} tone="neutral" />
        <Badge text={t("jev.advisory")} tone="info" label={`jev-advice-badge ${id()}`} />
        {advice().mode === "" ? null : (
          <Text class="text-xs font-medium text-muted-foreground" accessibilityLabel={`jev-advice-mode ${id()}`}>
            {modeLabel(advice().mode)}
          </Text>
        )}
      </View>
      {advice().running ? (
        <View class="flex-row items-center gap-2">
          <Glyph name="Loader2" size={GLYPH_SIZE.badge} tone="primary" />
          <Text class="text-xs text-muted-foreground">{t("jev.consulting")}</Text>
        </View>
      ) : advice().failed || !hasAdvice() ? (
        <ErrorBanner
          compact
          label={`jev-advice-error ${id()}`}
          text={advice().error !== "" ? advice().error : t("jev.unavailable")}
        />
      ) : (
        <View class="min-w-0 gap-1.5">
          {advice().verdict !== "" ? (
            <AdviceLine label={t("jev.verdict")} value={verdictLabel(advice().verdict)} />
          ) : (
            <AdviceLine label={t("jev.recommendation")} value={advice().recommendation} />
          )}
          {advice().confidence === null ? null : (
            <AdviceLine label={t("jev.confidence")} value={percent(advice().confidence ?? 0)} />
          )}
          {advice().probabilities.length === 0 ? null : (
            <View class="min-w-0 gap-1" accessibilityLabel={`jev-advice-probabilities ${id()}`}>
              <Text class="text-xs text-muted-foreground">{t("jev.probabilities")}</Text>
              {advice().probabilities.map((entry) => (
                <AdviceLine label={entry.label} value={percent(entry.value)} />
              ))}
            </View>
          )}
          {advice().provider === "" && advice().model === "" ? null : (
            <Text class="min-w-0 truncate font-mono text-xs text-muted-foreground" accessibilityLabel={`jev-advice-source ${id()}`}>
              {`${t("jev.provider")}: ${advice().provider} · ${t("jev.model")}: ${advice().model}`}
            </Text>
          )}
        </View>
      )}
      <Text class="text-xs text-muted-foreground" accessibilityLabel={`jev-advice-note ${id()}`}>
        {t("jev.advisoryOnly")}
      </Text>
    </View>
  );
}
