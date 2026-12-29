import { Text, View } from "nsh";
import { Progress } from "nsh/base";
import { openPanel } from "../../panels";
import { confirmPhase, currentPhase, phaseTitle, pipelineBusy, pipelineError, startPipeline } from "../../pipeline";
import { openTaskView, snapshot, t } from "../../store";
import type { AcceptanceCheck, AcceptanceReport, AcceptanceUnknown, Claim, PipelineStage, Project } from "../../types";
import { BAR_INDICATOR, BAR_TRACK } from "../../ui/data";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { ActionButton, fullTip, HintBox, Tip } from "../../ui/kit";
import { Badge, CollapsibleSection, card, ErrorBanner } from "../../ui/surfaces";

/** Matches `DEFAULT_MAX_ROUNDS` of `pipeline/acceptance.rs` when a stage carries no report. */
const DEFAULT_MAX_ROUNDS = 4;

export function PhaseBadge(props: { status: PipelineStage["status"] }) {
  switch (props.status) {
    case "pending": return <Badge text={t("state.pending")} tone="neutral" />;
    case "working": return <Badge text={t("state.running")} tone="info" />;
    case "confirm": return <Badge text={t("state.waiting")} tone="warn" />;
    case "checking": return <Badge text={t("builder.status.checking")} tone="info" />;
    case "interrupted": return <Badge text={t("state.interrupted")} tone="warn" />;
    case "failed": return <Badge text={t("state.failed")} tone="bad" />;
    case "passed": return <Badge text={t("builder.passed")} tone="ok" />;
  }
}

/** The same refinement rule the host applies before opening another round (`pipeline.rs`). */
function canRetryStage(stage: PipelineStage): boolean {
  if (stage.status !== "failed") return false;
  const report = stage.acceptance;
  const nonRefinable = /non-refinable/i.test(stage.error ?? "");
  const refinable = (report?.refinable ?? true) && !nonRefinable;
  const roundsLeft = report === undefined
    ? stage.corrections + 1 < DEFAULT_MAX_ROUNDS
    : report.round + 1 < report.maxRounds;
  return refinable && roundsLeft;
}

const scoreNumber = (value: number): string => (Number.isFinite(value) ? value.toFixed(2) : "0.00");

function ClaimTip(claim: Claim): string {
  const lines = [claim.text];
  if (claim.expected !== undefined || claim.actual !== undefined) {
    lines.push(`${claim.expected ?? ""} → ${claim.actual ?? ""}`);
  }
  if (claim.artifact !== undefined && claim.artifact !== "") lines.push(claim.artifact);
  return lines.join("\n");
}

function ClaimLine(props: { claim: Claim }) {
  const claim = (): Claim => props.claim;
  return (
    <View class="min-w-0 gap-0.5" accessibilityLabel={`acceptance-claim ${claim().id}`}>
      <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
        <Badge tone={claim().passed ? "ok" : "bad"} icon={claim().passed ? "Check" : "XCircle"} text={claim().passed ? t("builder.passed") : t("builder.failed")} />
        <Tip tip={<HintBox text={ClaimTip(claim())} wide />} class="min-w-0 flex-1">
          <Text class="line-clamp-2 text-xs text-foreground">{claim().text}</Text>
        </Tip>
      </View>
      {claim().artifact === undefined || claim().artifact === "" ? null : (
        <Tip tip={fullTip(claim().artifact!)} class="min-w-0">
          <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{claim().artifact}</Text>
        </Tip>
      )}
    </View>
  );
}

function CheckLine(props: { check: AcceptanceCheck }) {
  const check = (): AcceptanceCheck => props.check;
  return (
    <View class="min-w-0 gap-0.5" accessibilityLabel={`acceptance-check ${check().id}`}>
      <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
        <Badge tone={check().passed ? "ok" : "bad"} icon={check().passed ? "Check" : "XCircle"} text={check().passed ? t("builder.passed") : t("builder.failed")} />
        {check().required ? null : <Badge tone="neutral" text={t("setup.optional")} />}
        <Text class="font-mono text-xs text-muted-foreground">{check().kind}</Text>
        <Text class="min-w-0 flex-1 text-xs text-foreground">{check().title}</Text>
        {check().exitCode === null || check().exitCode === undefined ? null : (
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("pipeline.exitCode")} ${check().exitCode}`}</Text>
        )}
      </View>
      {check().error ? (
        <Tip tip={fullTip(check().error!)} class="min-w-0">
          <Text class="line-clamp-2 font-mono text-xs text-destructive">{check().error}</Text>
        </Tip>
      ) : null}
    </View>
  );
}

function UnknownLine(props: { unknown: AcceptanceUnknown }) {
  const unknown = (): AcceptanceUnknown => props.unknown;
  return (
    <View class="min-w-0 flex-row items-start gap-1.5" accessibilityLabel={`acceptance-unknown ${unknown().id}`}>
      <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone="warning" />
      <Tip tip={unknown().value ? fullTip(unknown().value!) : undefined} class="min-w-0 flex-1">
        <Text class="text-xs text-foreground">{unknown().text}</Text>
      </Tip>
    </View>
  );
}

function AcceptanceSection(props: { stage: PipelineStage; report: AcceptanceReport }) {
  const report = (): AcceptanceReport => props.report;
  const checks = (): AcceptanceCheck[] => report().checks ?? [];
  const claims = (): Claim[] => report().claims ?? [];
  const unknowns = (): AcceptanceUnknown[] => report().unknowns ?? [];
  const artifacts = (): string[] => report().artifacts ?? [];
  const roundText = (): string => `${report().round + 1}/${report().maxRounds}`;
  const scoreText = (): string => `${scoreNumber(report().score)} / ${scoreNumber(report().threshold)}`;
  const scoreValue = (): number => Math.max(0, Math.min(100, Math.round(report().score * 100)));
  return (
    <CollapsibleSection
      title={t("delegation.report")}
      icon="ShieldCheck"
      label={`pipeline-acceptance ${props.stage.id}`}
      triggerLabel={`pipeline-acceptance-toggle ${props.stage.id}`}
      inset
      badge={
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Badge tone={report().passed ? "ok" : "bad"} icon={report().passed ? "Check" : "XCircle"} text={report().passed ? t("builder.passed") : t("builder.failed")} />
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("builder.rounds")} ${roundText()}`}</Text>
          {report().refinable ? <Badge tone="info" text={t("asset.promptRefine")} /> : null}
        </View>
      }
      contentClass="gap-2 border-t border-border/60 p-2.5"
    >
      <View class="gap-1.5">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="font-mono text-xs tabular-nums text-foreground">{`${t("builder.rounds")} ${roundText()}`}</Text>
          <View class="min-w-16 flex-1">
            <Progress
              accessibilityLabel={`pipeline-score ${props.stage.id}`}
              value={scoreValue()}
              trackClass={BAR_TRACK}
              indicatorClass={report().passed ? "h-1.5 rounded-full bg-success" : "h-1.5 rounded-full bg-destructive"}
            />
          </View>
          <Tip tip={fullTip(scoreText())} class="shrink-0">
            <Text class="font-mono text-xs tabular-nums text-foreground">{scoreText()}</Text>
          </Tip>
        </View>
        {report().stopReason ? (
          <Tip tip={fullTip(report().stopReason!)} class="min-w-0">
            <Text class="line-clamp-2 font-mono text-xs text-muted-foreground">{report().stopReason}</Text>
          </Tip>
        ) : null}
      </View>
      {checks().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`pipeline-checks ${props.stage.id}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("builder.checks")}</Text>
          {checks().map((check) => <CheckLine check={check} />)}
        </View>
      )}
      {claims().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`pipeline-claims ${props.stage.id}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("task.calls")}</Text>
          {claims().map((claim) => <ClaimLine claim={claim} />)}
        </View>
      )}
      {unknowns().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`pipeline-unknowns ${props.stage.id}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("project.unknowns")}</Text>
          {unknowns().map((unknown) => <UnknownLine unknown={unknown} />)}
        </View>
      )}
      {artifacts().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`pipeline-artifacts ${props.stage.id}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("tui.section.files")}</Text>
          {artifacts().map((path) => (
            <Tip tip={fullTip(path)} class="min-w-0">
              <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{path}</Text>
            </Tip>
          ))}
        </View>
      )}
    </CollapsibleSection>
  );
}

export function PipelinePlan(props: { project: Project }) {
  const run = () => props.project.pipeline;
  const current = () => currentPhase(run());
  const act = (ok: boolean) => {
    const active = run(), taskId = current()?.taskId;
    if (active && taskId) confirmPhase(active, taskId, ok);
  };
  const roundLabel = (stage: PipelineStage): string | null => {
    if (stage.acceptance !== undefined) return `${stage.acceptance.round + 1}/${stage.acceptance.maxRounds}`;
    if (stage.corrections > 0 || stage.status !== "pending") return `${stage.corrections + 1}/${DEFAULT_MAX_ROUNDS}`;
    return null;
  };
  return (
    <View class="gap-2" accessibilityLabel="pipeline-plan">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        {run()?.status !== "running" ? (
          <ActionButton label={t("common.start")} icon="Play" primary small disabled={pipelineBusy()} onPress={() => startPipeline(props.project.id, true)} />
        ) : <View />}
        <ActionButton
          label={t("ux.rebuild.metrics")}
          icon="Gauge"
          small
          accessibilityLabel="pipeline-quality-link"
          hint={t("ux.rebuild.metrics")}
          onPress={() => openPanel("task-quality")}
        />
      </View>
      {pipelineError(props.project.id) === "" ? null : <ErrorBanner label="pipeline-error" text={pipelineError(props.project.id)} compact />}
      {(run()?.stages ?? []).map((stage) => (
        <View class={`min-w-0 gap-2 ${card()}`} accessibilityLabel={phaseTitle(stage)}>
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">{phaseTitle(stage)}</Text>
            <View class="flex-row flex-wrap items-center gap-1.5">
              {roundLabel(stage) === null ? null : (
                <Text class="font-mono text-xs tabular-nums text-muted-foreground" accessibilityLabel={`pipeline-round ${stage.id}`}>
                  {`${t("builder.rounds")} ${roundLabel(stage)}`}
                </Text>
              )}
              <PhaseBadge status={stage.status} />
            </View>
          </View>
          {stage.gate === null ? null : (
            <Tip tip={fullTip(stage.gate)} class="min-w-0">
              <Text class="line-clamp-2 font-mono text-xs text-muted-foreground">{stage.gate}</Text>
            </Tip>
          )}
          {stage.status === "confirm" ? (stage.produces ?? []).map((path) => (
            <Tip tip={fullTip(path)} class="min-w-0">
              <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{path}</Text>
            </Tip>
          )) : null}
          {stage.error ? <ErrorBanner label="pipeline-phase-error" text={stage.error} compact /> : null}
          {stage.result?.exitCode == null && !stage.result?.output ? null : (
            <View class="gap-1">
              {stage.result?.exitCode == null ? null : <Text class="text-xs text-muted-foreground">{`${t("pipeline.exitCode")} ${stage.result.exitCode}`}</Text>}
              {stage.result?.output ? <Text class="font-mono text-xs text-foreground">{stage.result.output}</Text> : null}
            </View>
          )}
          {stage.acceptance === undefined ? null : <AcceptanceSection stage={stage} report={stage.acceptance} />}
          {stage.id !== current()?.id ? null : (
            <View class="flex-row flex-wrap items-center gap-2">
              {stage.taskId && snapshot().tasks.some((task) => task.id === stage.taskId) ? (
                <ActionButton label={t("task.open")} icon="MessageSquareText" small onPress={() => openTaskView(stage.taskId!)} />
              ) : null}
              {stage.status === "confirm" ? (
                <>
                  <ActionButton label={t("chat.approve")} primary small disabled={pipelineBusy()} onPress={() => act(true)} />
                  <ActionButton label={t("chat.reject")} destructive small disabled={pipelineBusy()} onPress={() => act(false)} />
                </>
              ) : null}
              {stage.status === "interrupted" ? (
                <ActionButton label={t("resource.resume")} icon="Play" primary small disabled={pipelineBusy()} onPress={() => startPipeline(props.project.id)} />
              ) : null}
              {canRetryStage(stage) ? (
                <ActionButton
                  label={t("task.failureRetry")}
                  icon="RefreshCw"
                  small
                  hint={t("task.failureRetry")}
                  disabled={pipelineBusy()}
                  onPress={() => startPipeline(props.project.id)}
                />
              ) : null}
            </View>
          )}
        </View>
      ))}
    </View>
  );
}
