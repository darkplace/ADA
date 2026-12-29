import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { fmtDate } from "../format";
import { GLYPH_SIZE, Glyph } from "../glyph";
import type { IconName } from "../icons";
import { openTaskView, selectedProjectId, snapshot, t } from "../store";
import type { Analysis, Unknown } from "../types";
import { stateLabel } from "./labels";
import { Meter } from "../ui/data";
import { DISABLED, FOCUS, fullTip } from "../ui/kit";
import { type BadgeToneName, Badge, CollapsibleSection, Count, EmptyState, StateBadge } from "../ui/surfaces";

// The two ledgers of a project page: what the specialist reported and what its analyses left
// unanswered. Both come flat in the snapshot with a `projectId`; the page keeps the open project's.

const SEVERITY: Record<Unknown["severity"], { tone: BadgeToneName; icon: IconName; key: string }> = {
  high: { tone: "bad", icon: "TriangleAlert", key: "pjSevHigh" },
  medium: { tone: "warning", icon: "CircleAlert", key: "pjSevMedium" },
  low: { tone: "neutral", icon: "Info", key: "pjSevLow" },
};

/** The legacy order: the open ones first and, inside each group, the oldest first. */
function ledgerOrder(rows: Unknown[]): Unknown[] {
  return rows
    .map((row, index) => ({ row, index }))
    .sort((a, b) => {
      const open = Number(a.row.closedBy !== null) - Number(b.row.closedBy !== null);
      if (open !== 0) return open;
      return a.row.createdAt - b.row.createdAt || a.index - b.index;
    })
    .map((entry) => entry.row);
}

const analysesOf = (): Analysis[] => snapshot().analyses.filter((row) => row.projectId === selectedProjectId());
const unknownsOf = (): Unknown[] => ledgerOrder(snapshot().unknowns.filter((row) => row.projectId === selectedProjectId()));

function AnalysisRow(props: { row: Analysis }) {
  const r = () => props.row;
  const content = (
    <View class="gap-1.5">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <StateBadge state={r().state} text={stateLabel(r().state)} />
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Count icon="Paperclip" text={`${t("project.evidence")}: ${r().evidence}`} />
          <Text class="text-xs text-muted-foreground">{fmtDate(r().createdAt)}</Text>
        </View>
      </View>
      <View class="min-w-0 overflow-hidden" tooltip={fullTip(r().objective)}>
        <Text class="line-clamp-2 min-w-0 text-sm text-foreground">{r().objective}</Text>
      </View>
    </View>
  );

  if (r().taskId !== "") {
    return (
      <Button
        accessibilityLabel={`analysis ${r().id}`}
        onPress={() => openTaskView(r().taskId)}
        class={`w-full items-stretch border-b border-border/50 px-4 py-3 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
      >
        {content}
      </Button>
    );
  }
  return (
    <View class="border-b border-border/50 px-4 py-3" accessibilityLabel={`analysis ${r().id}`}>
      {content}
    </View>
  );
}

export function AnalysesSection() {
  return (
    <CollapsibleSection
      defaultOpen
      label="project-analyses"
      title={t("project.reports")}
      icon="Bot"
      badge={analysesOf().length === 0 ? undefined : <Count icon="Bot" text={String(analysesOf().length)} label="project-analyses-count" />}
      contentClass="border-t border-border/50"
    >
      {analysesOf().length === 0 ? (
        <View class="p-4" accessibilityLabel="project-analyses-empty">
          <EmptyState icon="Bot" text={t("builder.noActivity")} />
        </View>
      ) : (
        <View>{analysesOf().map((row) => <AnalysisRow row={row} />)}</View>
      )}
    </CollapsibleSection>
  );
}

function UnknownRow(props: { row: Unknown }) {
  const r = () => props.row;
  const closed = () => r().closedBy !== null;
  const severity = () => SEVERITY[r().severity] ?? SEVERITY.low;
  return (
    <View class="gap-1.5 border-b border-border/50 px-4 py-3" accessibilityLabel={`unknown ${r().id}`}>
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Badge icon={severity().icon} tone={severity().tone} text={t(severity().key)} label={`unknown-severity ${r().id}`} />
          {closed() ? (
            <Badge icon="Check" tone="success" text={t("project.closed")} label={`unknown-state ${r().id}`} />
          ) : (
            <Badge icon="CircleHelp" tone="primary" text={t("project.open")} label={`unknown-state ${r().id}`} />
          )}
        </View>
        <Text class="text-xs text-muted-foreground">{fmtDate(r().createdAt)}</Text>
      </View>
      <View class="min-w-0 overflow-hidden" tooltip={fullTip(r().question)}>
        <Text class="line-clamp-2 min-w-0 text-sm text-foreground">{r().question}</Text>
      </View>
      {r().settle === "" ? null : (
        <View class="flex-row items-start gap-1.5">
          <Glyph name="Target" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{`${t("project.resolution")}: ${r().settle}`}</Text>
        </View>
      )}
      {r().probes.length === 0 ? null : (
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Glyph name="ScanSearch" size={GLYPH_SIZE.badge} tone="neutral" />
          {r().probes.map((probe) => (
            <Badge text={probe} />
          ))}
        </View>
      )}
      {closed() && r().resolution !== "" ? (
        <View class="flex-row items-start gap-1.5" accessibilityLabel={`unknown-resolution ${r().id}`}>
          <Glyph name="Check" size={GLYPH_SIZE.badge} tone="success" />
          <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{`${t("project.resolution")}: ${r().resolution}`}</Text>
        </View>
      ) : null}
    </View>
  );
}

export function UnknownsSection() {
  const open = () => unknownsOf().filter((row) => row.closedBy === null).length;
  return (
    <CollapsibleSection
      defaultOpen
      label="project-unknowns"
      title={t("project.unknowns")}
      icon="CircleHelp"
      badge={
        unknownsOf().length === 0 ? undefined : (
          <Count
            icon="CircleHelp"
            tone={open() > 0 ? "warning" : "neutral"}
            text={t("tui.project.unknownsOpen").replace("{open}", String(open())).replace("{total}", String(unknownsOf().length))}
            label="project-unknowns-count"
          />
        )
      }
      contentClass="border-t border-border/50"
    >
      {unknownsOf().length === 0 ? (
        <View class="p-4" accessibilityLabel="project-unknowns-empty">
          <EmptyState icon="CircleHelp" text={t("builder.noActivity")} />
        </View>
      ) : (
        <View>
          <View class="border-b border-border/50 px-4 py-2.5" accessibilityLabel="project-unknowns-meter">
            <Meter
              value={open()}
              scale={unknownsOf().length}
              tone={open() > 0 ? "warning" : "primary"}
              wide
              label={t("project.openCount").replace("{n}", String(open()))}
            />
          </View>
          <View>{unknownsOf().map((row) => <UnknownRow row={row} />)}</View>
        </View>
      )}
    </CollapsibleSection>
  );
}
