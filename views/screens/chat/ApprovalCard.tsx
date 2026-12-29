import { signal, Text, token, View } from "nsh";
import { Input } from "nsh/base";
import { currentTask, pendingApproval, resolveApproval, type Approval, type ApprovalDecision } from "../../chat";
import type { Patch } from "../../types";
import { ActionButton, DISABLED, fill, FOCUS, round } from "../../ui/kit";
import { Badge, ErrorBanner, Fact, TonePanel } from "../../ui/surfaces";
import { Glyph, GlyphTile, GLYPH_SIZE } from "../../glyph";
import { t } from "../../store";
import { normalizePermissionMode, permissionLabelKey } from "../../ui/permission-picker";
import { PatchReview } from "./PatchReview";

const DECISION_KEYS: Record<ApprovalDecision, string> = {
  once: "decidedOnce",
  task: "decidedTask",
  allowAllForTask: "chat.allowAllForTask",
  deny: "decidedDeny",
};

const CATEGORY_KEYS: Record<string, string> = {
  read_outside: "cat_read_outside",
  write_outside: "cat_write_outside",
  shell_important: "cat_shell_important",
  network: "cat_network",
  delete: "cat_delete",
};

const REASON_KEYS = new Set([
  "read-only",
  "write",
  "outside-source",
  "execute",
  "code",
  "destructive",
  "elevated",
  "delegate",
  "patch",
  "plugin",
  "unknown",
]);

function parseArgsJson(text: string): { args: Record<string, unknown> } | { error: string } {
  try {
    const parsed = JSON.parse(text) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { error: t("chat.argsJson") };
    }
    return { args: parsed as Record<string, unknown> };
  } catch (err) {
    return { error: fill(t("chat.jsonInvalid"), { error: err instanceof Error ? err.message : String(err) }) };
  }
}

function initialArgsText(detail: string): string {
  const trimmed = detail.trim();
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return JSON.stringify(parsed, null, 2);
      }
    } catch {
      // Keep raw text when detail is not valid JSON
    }
  }
  return detail;
}

/**
 * The patch an `apply_patch` call waits on, when the shell sent it: the review draws it whole, and it
 * is approved or rejected as proposed, never remembered for the task (legacy `ApprovalCard.tsx:22-38`).
 */
const reviewed = (): Patch | null => {
  const approval = pendingApproval();
  return approval?.tool === "apply_patch" ? (approval.patch ?? null) : null;
};

/** What the running turn waits on: the review of its patch, or the tool and its decisions. */
export function ApprovalCard() {
  return <>{reviewed() === null ? <PendingApproval /> : <PatchReview patch={reviewed} />}</>;
}

function DecidedCard(props: { approval: Approval }) {
  const d = () => props.approval.decision ?? "deny";
  const tone = () => (d() === "deny" ? "bad" : props.approval.editedArgs !== undefined ? "info" : "ok");
  return (
    <View
      class={`flex-row flex-wrap items-center gap-2 border border-border bg-card px-3 py-2 ${round("card")}`}
      accessibilityLabel="approval-card"
    >
      <Glyph name="ShieldAlert" size={13} tone="neutral" />
      <Text class="font-mono text-xs text-foreground">{props.approval.tool}</Text>
      <Badge label="approval-decision" tone={tone()} text={t(DECISION_KEYS[d()])} />
      {props.approval.editedArgs !== undefined ? <Badge tone="info" text={t("chat.edit")} /> : null}
      {d() === "deny" && props.approval.rejectReason ? (
        <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{`“${props.approval.rejectReason}”`}</Text>
      ) : null}
    </View>
  );
}

/**
 * Any other gated call: risk/reason/Jev metadata, elevation warning, editable JSON arguments,
 * rejection reason input, and compact Decided view after resolution.
 */
function PendingApproval() {
  const mode = signal<"view" | "edit" | "reject">("view");
  const argsDraft = signal("");
  const rejectDraft = signal("");
  const editError = signal<string | null>(null);
  let lastCallId = "";

  const approval = (): Approval | null => pendingApproval();
  const current = approval();
  if (current !== null && current.callId !== lastCallId) {
    lastCallId = current.callId;
    mode.set("view");
    argsDraft.set(initialArgsText(current.detail));
    rejectDraft.set("");
    editError.set(null);
  }

  const decision = () => approval()?.decision ?? null;
  if (current !== null && decision() !== null) {
    return <DecidedCard approval={current} />;
  }

  const isPlugin = (): boolean => {
    const a = approval();
    return a !== null && (a.pluginTool === true || a.tool.startsWith("plugin__"));
  };
  const allowForTaskVisible = (): boolean => approval()?.risk !== "high" || isPlugin();
  const permissionMode = () => normalizePermissionMode(currentTask()?.permissionMode);
  const categoryText = (): string => {
    const c = approval()?.category ?? "";
    if (c === "") return "";
    const key = CATEGORY_KEYS[c];
    if (key !== undefined) return t(key);
    return REASON_KEYS.has(c) ? t(`chat.permissionReason.${c}`) : c;
  };
  const reasonText = (): string => {
    const r = approval()?.reason ?? "";
    if (r === "") return "";
    return REASON_KEYS.has(r) ? t(`chat.permissionReason.${r}`) : r;
  };
  const jevText = (): string => {
    const v = approval()?.jevVerdict ?? "";
    if (v === "") return "";
    return v === "accept" ? t("chat.permissionJevAccept") : v;
  };

  const submitEdit = () => {
    const parsed = parseArgsJson(argsDraft());
    if ("error" in parsed) {
      editError.set(parsed.error);
      return;
    }
    editError.set(null);
    resolveApproval("once", { args: parsed.args });
  };

  const submitReject = () => {
    const reason = rejectDraft().trim();
    resolveApproval("deny", reason === "" ? undefined : { reason });
  };

  return (
    <View
      class={`gap-2 border bg-card px-3 py-3 ${round("card")}`}
      style={{ borderColor: token("warning") }}
      accessibilityLabel="approval-card"
    >
      <View class="flex-row flex-wrap items-center gap-2">
        <GlyphTile name="ShieldAlert" tone="warning" small />
        <Badge tone="warn" text={t("chat.approvalNeeded")} />
        {permissionMode() === "auto" ? <Badge tone="warn" icon="Zap" label="approval-mode" text={t(permissionLabelKey(permissionMode()))} /> : null}
        <Text class="text-sm text-foreground">{t("chat.wantsToRun")}</Text>
        <Text class="font-mono text-sm font-medium text-foreground">{approval()?.tool ?? ""}</Text>
      </View>

      {approval()?.risk !== undefined || categoryText() !== "" || reasonText() !== "" || jevText() !== "" ? (
        <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel="approval-meta">
          {approval()?.risk !== undefined ? (
            <Badge
              tone={approval()?.risk === "high" ? "bad" : approval()?.risk === "medium" ? "warn" : "ok"}
              text={t(`chat.permissionRisk.${approval()?.risk}`)}
            />
          ) : null}
          {categoryText() !== "" ? <Text class="text-xs text-muted-foreground" accessibilityLabel="approval-category">{categoryText()}</Text> : null}
          {reasonText() !== "" ? <Text class="text-xs text-muted-foreground">{reasonText()}</Text> : null}
          {jevText() !== "" ? <Text class="text-xs text-muted-foreground">{jevText()}</Text> : null}
        </View>
      ) : null}

      {approval()?.elevated === true ? (
        <TonePanel tone="warning" icon="ShieldAlert" title={t("chat.elevationTitle")} label="approval-elevated">
          <Text class="text-xs text-foreground">{t("chat.elevationBody")}</Text>
        </TonePanel>
      ) : null}

      <View class="flex-row flex-wrap gap-x-4">
        <Fact layout="stacked" label={t("settings.nativeTool")} value={approval()?.tool ?? ""} />
      </View>

      {mode() === "edit" ? (
        <View class="gap-1.5">
          <Input
            accessibilityLabel={t("chat.arguments")}
            multiline
            value={argsDraft()}
            onChange={(event) => argsDraft.set(event.value)}
            class={`min-h-24 border border-border/80 bg-input p-2 font-mono text-xs text-foreground hover:border-ring/70 ${FOCUS} ${DISABLED} ${round("control")}`}
          />
        </View>
      ) : (
        <Text class="font-mono text-xs text-foreground" accessibilityLabel="approval-detail">
          {approval()?.detail ?? ""}
        </Text>
      )}

      {(approval()?.summary ?? "") === "" ? null : (
        <Text class="text-xs text-muted-foreground" accessibilityLabel="approval-summary">
          {approval()?.summary ?? ""}
        </Text>
      )}

      {mode() === "reject" ? (
        <Input
          autoFocus
          accessibilityLabel={t("chat.why")}
          placeholder={t("chat.whyNot")}
          value={rejectDraft()}
          onChange={(event) => rejectDraft.set(event.value)}
          class={`border border-border/80 bg-input px-2.5 py-1.5 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${DISABLED} ${round("control")}`}
        />
      ) : null}

      {editError() === null ? null : <ErrorBanner compact label="approval-edit-error" text={editError() ?? ""} />}

      <View class="flex-row flex-wrap justify-end gap-2">
        {mode() === "view" ? (
          <>
            <ActionButton
              icon="X"
              label={t("chat.reject")}
              accessibilityLabel="approval deny"
              destructive
              onPress={() => resolveApproval("deny")}
            />
            <ActionButton
              icon="MessageSquare"
              label={t("chat.why")}
              accessibilityLabel="approval reject-reason"
              onPress={() => {
                editError.set(null);
                mode.set("reject");
              }}
            />
            <ActionButton
              icon="Pencil"
              label={t("chat.edit")}
              accessibilityLabel="approval edit"
              onPress={() => {
                editError.set(null);
                argsDraft.set(initialArgsText(approval()?.detail ?? "{}"));
                mode.set("edit");
              }}
            />
            {allowForTaskVisible() ? (
              <ActionButton
                icon="Check"
                label={t("chat.allowForTask")}
                accessibilityLabel="approval task"
                primary
                onPress={() => resolveApproval("task")}
              />
            ) : null}
            {isPlugin() ? (
              <ActionButton
                icon="ShieldAlert"
                label={t("chat.allowAllForTask")}
                accessibilityLabel="approval allowAllForTask"
                onPress={() => resolveApproval("allowAllForTask")}
              />
            ) : null}
            <ActionButton
              icon="Check"
              label={t("chat.approve")}
              accessibilityLabel="approval once"
              primary
              onPress={() => resolveApproval("once")}
            />
          </>
        ) : (
          <>
            <ActionButton
              icon="ArrowLeft"
              label={t("common.back")}
              accessibilityLabel="approval back"
              onPress={() => {
                editError.set(null);
                mode.set("view");
              }}
            />
            {mode() === "edit" ? (
              <ActionButton
                icon="Check"
                label={t("chat.runWith")}
                accessibilityLabel="approval run-with"
                primary
                onPress={submitEdit}
              />
            ) : (
              <ActionButton
                icon="X"
                label={t("chat.reject")}
                accessibilityLabel="approval reject-confirm"
                destructive
                onPress={submitReject}
              />
            )}
          </>
        )}
      </View>
    </View>
  );
}
