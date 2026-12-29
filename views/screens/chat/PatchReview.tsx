import { signal, Text, View } from "nsh";
import { DiffView } from "nsh/base";
import { decidePatch, patchDecisionOf } from "../../chat";
import type { Patch } from "../../types";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { t } from "../../store";
import { SegmentedChoice } from "../../ui/inputs";
import { ActionButton, fullTip, round, Tip } from "../../ui/kit";
import { Badge } from "../../ui/surfaces";

/* A proposed patch: its files and its diff rendered via native `DiffView`, approved or rejected by
   the person (legacy `PatchReview.tsx:16-68`, specs/desktop-ui R2.4). */

const splitMode = signal(false);

/**
 * The review of one patch: the header that warns what it proposes, its files with what happened to
 * each and the lines they changed, a Unified/Split layout switcher, and native `DiffView`. Approve
 * and reject post `ada.chat.patch.decide`; the answer hides the card.
 */
export function PatchReview(props: { patch: () => Patch | null }) {
  const id = () => props.patch()?.id ?? "";
  const files = () => props.patch()?.files ?? [];
  const busy = () => patchDecisionOf(id()) !== null;
  const decide = (decision: "approve" | "reject") => {
    const patch = props.patch();
    if (patch !== null) decidePatch(patch, decision);
  };
  return (
    <>
      {props.patch() === null ? null : (
        <View class={`gap-3 border border-warning/50 bg-card px-3 py-3 ${round("card")}`} accessibilityLabel={`patch-review ${id()}`}>
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row flex-wrap items-center gap-2">
              <Glyph name="TriangleAlert" size={GLYPH_SIZE.section} tone="warning" />
              <Badge text={t("patch.approvalNeeded")} tone="warning" />
              <Text class="text-sm text-foreground" accessibilityLabel={`patch-proposes ${id()}`}>
                {t("patch.proposes").replace("{n}", String(files().length))}
              </Text>
            </View>
            <View class="flex-row flex-wrap items-center gap-2">
              <SegmentedChoice
                field={`patch-layout ${id()}`}
                small
                value={splitMode() ? "split" : "unified"}
                options={[
                  { value: "unified", label: "Unified" },
                  { value: "split", label: "Split" },
                ]}
                onChange={(next) => splitMode.set(next === "split")}
              />
              <ActionButton
                icon="X"
                label={t("patch.reject")}
                accessibilityLabel={`patch reject ${id()}`}
                small
                destructive
                disabled={busy()}
                onPress={() => decide("reject")}
              />
              <ActionButton
                icon="Check"
                label={t("patch.approveApply")}
                accessibilityLabel={`patch approve ${id()}`}
                small
                primary
                disabled={busy()}
                onPress={() => decide("approve")}
              />
            </View>
          </View>
          <View class="flex-row flex-wrap gap-x-4 gap-y-1" accessibilityLabel={`patch-files ${id()}`}>
            {files().map((file) => (
              <View class="min-w-0 max-w-full flex-row items-center gap-1.5" accessibilityLabel={`patch-file ${file.path}`}>
                <Badge text={file.status} label={`patch-file-status ${file.path}`} />
                <Tip tip={fullTip(file.path)} class="min-w-0 shrink">
                  <Text class="min-w-0 max-w-72 truncate font-mono text-xs text-foreground">{file.path}</Text>
                </Tip>
                <Text class="shrink-0 font-mono text-xs tabular-nums text-success">{`+${file.added}`}</Text>
                <Text class="shrink-0 font-mono text-xs tabular-nums text-destructive">{`-${file.removed}`}</Text>
              </View>
            ))}
          </View>
          <DiffView
            accessibilityLabel={`patch-diff ${id()}`}
            patch={props.patch()?.diff ?? ""}
            layout={splitMode() ? "split" : "unified"}
            inline="wordAlt"
            indicators="bars"
            lineNumbers
            background
            classes={{
              gutter: "border-r border-border/60 bg-muted/30",
              lineNumber: "font-mono text-xs text-muted-foreground",
              lineAdded: "bg-success/10",
              lineDeleted: "bg-destructive/10",
              wordAdded: "bg-success/25",
              wordDeleted: "bg-destructive/25",
              indicatorAdded: "bg-success",
              indicatorDeleted: "bg-destructive",
              separator: "bg-muted/40 text-xs text-muted-foreground",
              fileHeader: "border-b border-border/60 bg-muted/50 px-2 py-1 font-mono text-xs text-foreground",
            }}
            class={`h-80 w-full overflow-hidden border border-border/80 bg-input ${round("control")}`}
          />
        </View>
      )}
    </>
  );
}
