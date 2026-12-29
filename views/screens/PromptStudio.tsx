import { Clipboard, Scroll, Text, View, effect, host, signal, windowSize } from "nsh";
import { Button, Collapsible, Editor, HoverCard, Input, Progress, ResizablePanel, ResizablePanelGroup, Select } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { diagnosticKey } from "../i18n-studio";
import { PROMPT_FAMILIES, critiquePrompt, directorProposal, directorRefineRequest, directorRequest, familyContract, refineRuleProposal, ruleProposals, ruleResult, type PromptFamily, type PromptProposal, type PromptStudioRequest, type PromptStudioResult, type PromptVariantLabel } from "../prompt-studio";
import { animated, snapshot, t } from "../store";
import { SegmentedTabs, SelectTrigger } from "../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, HintBox, buttonFilled, round } from "../ui/kit";
import { Drawer } from "../ui/overlays";
import { Badge, EmptyState } from "../ui/surfaces";

export const studioOpen = signal(snapshot().dev?.studio === true);
export const studioOnUse = signal<((prompt: string) => void) | null>(null);
const family = signal<PromptFamily>("free");
const idea = signal("");
const style = signal("");
const presetIdSignal = signal<string | undefined>(undefined);
const workflowSignal = signal<string | undefined>(undefined);
const result = signal<PromptStudioResult | null>(null);
const busy = signal(false);
const refiningLabel = signal<PromptVariantLabel | null>(null);
const notice = signal("");
const contractOpen = signal(false);
const drawerBodyWidth = signal<number | null>(null);
const activeTab = signal<"all" | PromptVariantLabel>("all");
const drafts = signal<Record<PromptVariantLabel, string>>({ safe: "", bold: "", experimental: "" });
const refineOpen = signal<Record<PromptVariantLabel, boolean>>({ safe: false, bold: false, experimental: false });
const refineInputs = signal<Record<PromptVariantLabel, string>>({ safe: "", bold: "", experimental: "" });

let serial = 0;
let studioBriefStarted = false;
let pending: { id: number; request: PromptStudioRequest; timer: ReturnType<typeof setTimeout> } | null = null;
let pendingRefine: { id: number; request: PromptStudioRequest; entry: PromptProposal; instruction: string; timer: ReturnType<typeof setTimeout> } | null = null;
let compiledFamily: PromptFamily = "free";

const REFINE_CHIPS = [
  { key: "dark", labelKey: "asset.promptRefineDark" },
  { key: "minimal", labelKey: "asset.promptRefineMinimal" },
  { key: "contrast", labelKey: "asset.promptRefineContrast" },
  { key: "camera", labelKey: "asset.promptRefineCamera" },
] as const;

const familyLabel = (value: PromptFamily): string => (value === "free" ? t("assets.gpu.free") : value);
const cap = (s: string) => `${s[0]!.toUpperCase()}${s.slice(1)}`;
const contractLabel = (): string => {
  const workflow = workflowSignal()?.trim();
  return workflow !== undefined && workflow !== "" ? workflow : familyLabel(family());
};
const makeRequest = (fam: PromptFamily): PromptStudioRequest => ({
  brief: idea().trim(),
  family: fam,
  style: style().trim(),
  ...(presetIdSignal() ? { presetId: presetIdSignal() } : {}),
  ...(workflowSignal() ? { workflow: workflowSignal() } : {}),
});

export function openPromptStudio(opts?: { brief?: string; family?: PromptFamily; presetId?: string; workflow?: string; style?: string; onUse?: (prompt: string) => void }): void {
  if (opts?.brief !== undefined) idea.set(opts.brief);
  if (opts?.family !== undefined) family.set(opts.family);
  presetIdSignal.set(opts?.presetId);
  workflowSignal.set(opts?.workflow);
  if (opts?.style !== undefined) style.set(opts.style);
  studioOnUse.set(opts?.onUse ?? null);
  notice.set("");
  studioOpen.set(true);
}

function finish(next: PromptStudioResult): void {
  if (pending) clearTimeout(pending.timer);
  pending = null;
  const nd = { ...drafts() };
  const no = { ...refineOpen() };
  const ni = { ...refineInputs() };
  for (const item of next.proposals) { nd[item.label] = item.prompt; no[item.label] = false; ni[item.label] = ""; }
  drafts.set(nd); refineOpen.set(no); refineInputs.set(ni);
  result.set(next);
  busy.set(false);
}
const fallback = () => { if (pending) finish(ruleResult(pending.request, "studioFallback")); };

function finishRefine(nextEntry: PromptProposal, engine?: PromptStudioResult["engine"]): void {
  if (pendingRefine) clearTimeout(pendingRefine.timer);
  pendingRefine = null;
  drafts.set({ ...drafts(), [nextEntry.label]: nextEntry.prompt });
  const cur = result();
  if (cur) result.set({ ...cur, ...(engine ? { engine } : {}), proposals: cur.proposals.map((item) => (item.label === nextEntry.label ? nextEntry : item)) });
  refiningLabel.set(null);
}
const fallbackRefine = () => { if (pendingRefine) finishRefine(refineRuleProposal(pendingRefine.request, pendingRefine.entry, pendingRefine.instruction)); };

host.on<{ requestId: number; results?: { label: string; raw: string }[]; error?: string }>("ada.prompt.refine", (event) => {
  if (pending && event.requestId === pending.id) {
    try {
      if (event.error || !Array.isArray(event.results)) throw new Error("director unavailable");
      const req = pending.request;
      const rules = ruleProposals(req);
      const proposals = (["safe", "bold", "experimental"] as const).map((label, index) => {
        try {
          const matches = event.results!.filter((e) => e?.label === label);
          if (matches.length !== 1 || typeof matches[0]!.raw !== "string" || !matches[0]!.raw.trim()) throw new Error("incomplete");
          return directorProposal(matches[0]!.raw, req, label);
        } catch { return rules[index]!; }
      });
      const engine = proposals.some((e) => e.source === "llm") ? "llm" : "rules";
      finish({ engine, proposals, ...(engine === "rules" ? { note: "studioFallback" } : {}) });
    } catch { fallback(); }
    return;
  }
  if (pendingRefine && event.requestId === pendingRefine.id) {
    try {
      if (event.error || !Array.isArray(event.results)) throw new Error("director unavailable");
      const entryLabel = pendingRefine.entry.label;
      const match = event.results.find((e) => e?.label === entryLabel) ?? event.results[0];
      if (!match || typeof match.raw !== "string" || !match.raw.trim()) throw new Error("incomplete");
      finishRefine(directorProposal(match.raw, pendingRefine.request, entryLabel), "llm");
    } catch { fallbackRefine(); }
  }
});

function create(): void {
  if (busy() || idea().trim().length < 2) return;
  compiledFamily = family();
  const request = makeRequest(compiledFamily);
  activeTab.set("all"); busy.set(true); notice.set(""); result.set(null);
  const id = ++serial;
  pending = { id, request, timer: setTimeout(fallback, 3 * (180 + 300) * 1000 + 5000) };
  try { host.post("ada.prompt.refine", { requestId: id, ...directorRequest(request) }); } catch { fallback(); }
}

function refineCard(entry: PromptProposal, instruction: string): void {
  const cleanInst = instruction.trim();
  if (cleanInst.length < 2 || refiningLabel() !== null || busy()) return;
  const request = makeRequest(compiledFamily);
  refiningLabel.set(entry.label); notice.set("");
  const id = ++serial;
  pendingRefine = { id, request, entry, instruction: cleanInst, timer: setTimeout(fallbackRefine, (180 + 300) * 1000 + 5000) };
  try { host.post("ada.prompt.refine", { requestId: id, ...directorRefineRequest(request, entry.spec, cleanInst, entry.label) }); } catch { fallbackRefine(); }
}

async function copy(prompt: string): Promise<void> {
  try { await Clipboard.writeText(prompt); notice.set("studioCopied"); } catch { notice.set("studioCopyFailed"); }
}

function ProposalCard(props: { entry: PromptProposal }) {
  const label = () => props.entry.label;
  const draft = () => drafts()[label()];
  const isRefineOpen = () => refineOpen()[label()];
  const refineInput = () => refineInputs()[label()];
  const notes = () => critiquePrompt(draft(), props.entry.spec, compiledFamily);

  const usePrompt = () => {
    const fn = studioOnUse();
    if (fn) { studioOnUse.set(null); studioOpen.set(false); fn(draft()); return; }
    void copy(draft());
  };
  const submitRefine = () => {
    const text = refineInput().trim();
    if (text.length < 2) return;
    refineCard(props.entry, text);
    refineInputs.set({ ...refineInputs(), [label()]: "" });
  };

  return (
    <View accessibilityLabel={`studio-variant ${label()}`} class={`gap-2.5 border border-border/70 bg-background/40 p-3.5 ${round("card")}`}>
      <View class="flex-row items-center justify-between gap-2">
        <Badge text={t(`asset.promptStudioLabel.${label()}`)} tone="info" />
        <HoverCard
          openDelay={250} closeDelay={200} placement="bottom" align="end"
          popupClass={`w-80 border border-border bg-popover p-3 shadow-md ${round("card")}`}
          trigger={
            <View focusable accessibilityLabel={`studio-checks-trigger ${label()}`} tooltip={<HintBox text={notes().length > 0 ? `${t("asset.promptStudioChecks")}: ${notes().map((note) => t(diagnosticKey(note))).join(" · ")}` : t("asset.promptStudioPass")} wide />} class={`flex-row items-center gap-1 border px-2 py-0.5 ${round("chip")} ${FOCUS} ${notes().length > 0 ? "border-warning/40 bg-warning/10" : "border-success/40 bg-success/10"}`}>
              <Glyph name={notes().length > 0 ? "AlertTriangle" : "ShieldCheck"} size={GLYPH_SIZE.badge} tone={notes().length > 0 ? "warning" : "success"} />
              <Text class={`text-xs font-medium ${notes().length > 0 ? "text-warning" : "text-success"}`}>{notes().length > 0 ? `${t("asset.promptStudioChecks")} (${notes().length})` : t("asset.promptStudioPass")}</Text>
            </View>
          }
        >
          <View class="gap-1.5" accessibilityLabel={`studio-checks-card ${label()}`}>
            {notes().length > 0 ? notes().map((note) => (
              <View class="flex-row items-start gap-1.5">
                <Glyph name="AlertTriangle" size={GLYPH_SIZE.badge} tone="warning" />
                <Text class="min-w-0 flex-1 text-xs text-warning">{t(diagnosticKey(note))}</Text>
              </View>
            )) : (
              <View class="flex-row items-center gap-1.5">
                <Glyph name="ShieldCheck" size={GLYPH_SIZE.badge} tone="success" />
                <Text class="text-xs text-success">{t("asset.promptStudioPass")}</Text>
              </View>
            )}
          </View>
        </HoverCard>
      </View>

      <View class="flex-row items-center justify-between gap-2">
        <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{t(`studioWhy${cap(label())}`)}</Text>
        <Text class="shrink-0 font-mono text-xs uppercase text-muted-foreground">{props.entry.source}</Text>
      </View>

      <Editor accessibilityLabel={`studio-prompt ${label()}`} value={draft()} language={null} lineNumbers={false} softWrap folding={false} indentGuides={false} activeLine={false} fontSize={12} lineHeight={18} onChange={(e) => { drafts.set({ ...drafts(), [label()]: e.value }); notice.set(""); }} class={`h-28 border border-border/80 bg-input p-2.5 hover:border-ring/70 ${round("control")} ${FOCUS}`} />

      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <ActionToolbar accessibilityLabel={`studio-actions ${label()}`}>
          <ActionToolbarGroup>
            <ActionButton small icon="Copy" label={t("notes.copy")} accessibilityLabel={`studio-copy ${label()}`} onPress={() => void copy(draft())} />
            <ActionButton small icon="Wand2" label={t("asset.promptRefine")} accessibilityLabel={`studio-refine-toggle ${label()}`} onPress={() => refineOpen.set({ ...refineOpen(), [label()]: !isRefineOpen() })} />
          </ActionToolbarGroup>
        </ActionToolbar>
        <ActionButton small primary icon="Check" label={t("asset.promptStudioUse")} accessibilityLabel={`studio-use ${label()}`} onPress={usePrompt} />
      </View>

      {isRefineOpen() || refiningLabel() === label() ? (
        <View class="gap-2 border-t border-border/60 pt-2.5" accessibilityLabel={`studio-refine-box ${label()}`}>
          <View class="flex-row items-center gap-1.5">
            <Input accessibilityLabel={`studio-refine-input ${label()}`} value={refineInput()} onChange={(e) => refineInputs.set({ ...refineInputs(), [label()]: e.value.slice(0, 500) })} placeholder={t("asset.promptRefinePlaceholder")} class={`h-8 min-w-0 flex-1 border border-border/80 bg-input px-2.5 text-xs text-foreground ${round("control")} ${FOCUS}`} />
            <ActionButton small icon={refiningLabel() === label() ? "Loader2" : "Wand2"} label={t("asset.promptRefineGo")} accessibilityLabel={`studio-refine-go ${label()}`} disabled={refiningLabel() !== null || busy() || refineInput().trim().length < 2} onPress={submitRefine} />
          </View>
          {refiningLabel() === label() ? <Progress accessibilityLabel={`studio-refine-progress ${label()}`} indeterminate trackClass="h-1 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1 w-1/3 rounded-full bg-primary" /> : null}
          <View class="flex-row flex-wrap gap-1.5">
            {REFINE_CHIPS.map((chip) => (
              <Button accessibilityLabel={`studio-refine-chip ${label()} ${chip.key}`} onPress={() => refineInputs.set({ ...refineInputs(), [label()]: t(chip.labelKey) })} class={`h-7 items-center justify-center border border-border/80 bg-input/60 px-2.5 hover:bg-accent ${round("chip")} ${FOCUS}`}>
                <Text class="text-xs text-muted-foreground">{t(chip.labelKey)}</Text>
              </Button>
            ))}
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function PromptStudio() {
  effect(() => {
    const brief = snapshot().dev?.studioBrief;
    if (!studioBriefStarted && studioOpen() && typeof brief === "string" && brief.trim()) {
      studioBriefStarted = true;
      idea.set(brief);
      setTimeout(create, 1200);
    }
  });
  const visibleProposals = () => {
    const cur = result();
    if (!cur) return [];
    return activeTab() === "all" ? cur.proposals : cur.proposals.filter((item) => item.label === activeTab());
  };
  const drawerWidth = () => Math.min(1040, Math.max(460, windowSize().width - 64));
  const wide = () => (drawerBodyWidth() !== null ? drawerBodyWidth()! >= 760 : drawerWidth() >= 760);

  const briefControls = () => (
    <View class="gap-3.5" accessibilityLabel="studio-composer">
      <Text class="text-xs text-muted-foreground">{t("asset.promptStudioHint")}</Text>

      <View class="gap-1.5">
        <Text class="text-xs font-medium text-foreground">{t("asset.promptStudioFamily")}</Text>
        <Select
          accessibilityLabel="studio-family-select" value={family()} disabled={busy()} searchable searchAccessibilityLabel="studio-family-search" searchPlaceholder={t("asset.promptStudioFamily")}
          items={PROMPT_FAMILIES.map((v) => ({ value: v, title: familyLabel(v) }))}
          onChange={(e) => { if (e.value !== null) family.set(e.value as PromptFamily); }}
          popupClass={`max-h-64 border border-border bg-popover p-1 shadow-md ${round("control")}`}
          itemClass={`flex-row items-center px-2 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-accent ${round("control")}`}
          trigger={<SelectTrigger compact value={familyLabel(family())} disabled={busy()} />}
        />
      </View>

      <View class="gap-1.5">
        <Text class="text-xs font-medium text-foreground">{t("asset.promptStudioIdea")}</Text>
        <Editor accessibilityLabel="studio-idea" value={idea()} language={null} lineNumbers={false} softWrap folding={false} indentGuides={false} activeLine={false} fontSize={13} lineHeight={19} placeholder={t("asset.promptStudioPlaceholder")} onChange={(e) => idea.set(e.value.slice(0, 1200))} class={`h-28 border border-border/80 bg-input p-2.5 hover:border-ring/70 ${round("control")} ${FOCUS}`} />
        <Text class="text-xs text-muted-foreground">{t("asset.promptStudioEnglish")}</Text>
      </View>

      <View class="gap-1.5">
        <Text class="text-xs font-medium text-foreground">{t("asset.style")}</Text>
        <Input accessibilityLabel="studio-style" value={style()} onChange={(e) => style.set(e.value.slice(0, 600))} placeholder={t("asset.styleHint")} class={`h-8 w-full border border-border/80 bg-input px-2.5 text-xs text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`} />
      </View>

      <View class={`overflow-hidden border border-border/70 ${round("control")}`}>
        <Collapsible
          open={contractOpen()}
          content={<View class="border-t border-border/60 p-2.5"><Text class="font-mono text-xs text-muted-foreground">{familyContract(family())}</Text></View>}
        >
          <Button accessibilityLabel="studio-accordion-contract" onPress={() => contractOpen.set(!contractOpen())} class={`w-full flex-row items-center gap-2 px-3 py-2 text-start hover:bg-accent/50 ${FOCUS}`}>
            <Glyph name={contractOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="flex-1 text-xs font-medium text-foreground">{t("asset.promptStudioFamily")}</Text>
            <Badge label="studio-contract-label" text={contractLabel()} />
          </Button>
        </Collapsible>
      </View>

      <View class="gap-2 pt-1">
        <Button
          accessibilityLabel="studio-create"
          disabled={busy() || idea().trim().length < 2}
          onPress={create}
          class={`${buttonFilled()} w-full ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED}`}
        >
          <Glyph name={busy() ? "Loader2" : "Sparkles"} size={GLYPH_SIZE.section} color="primary-foreground" />
          <Text class="text-sm font-medium text-primary-foreground">{t(busy() ? "studioWorking" : "studioMake")}</Text>
        </Button>
        {busy() ? <Progress accessibilityLabel="studio-progress" indeterminate trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1.5 w-1/3 rounded-full bg-primary" /> : null}
      </View>
    </View>
  );

  const proposalsControls = () => (
    <View class="min-h-0 flex-1 gap-3">
      {result() ? (
        <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2">
          <SegmentedTabs accessibilityLabel="studio-variant-tabs" value={activeTab()} options={[{ value: "all", label: t("examples.cloudAll") }, { value: "safe", label: t("asset.promptStudioLabel.safe") }, { value: "bold", label: t("asset.promptStudioLabel.bold") }, { value: "experimental", label: t("asset.promptStudioLabel.experimental") }]} onChange={(v) => activeTab.set(v as "all" | PromptVariantLabel)} />
          {notice() ? <Text accessibilityLabel="studio-notice" class="text-xs text-primary">{t(notice())}</Text> : null}
        </View>
      ) : null}
      {!result() && notice() ? <Text accessibilityLabel="studio-notice" class="text-xs text-primary">{t(notice())}</Text> : null}
      {result()?.note ? <Text accessibilityLabel="studio-fallback" class="text-xs text-muted-foreground">{t(result()!.note!)}</Text> : null}
      {result() ? (
        <View class="gap-3">
          {visibleProposals().map((entry) => <ProposalCard entry={entry} />)}
        </View>
      ) : (
        <View class="gap-3 py-6">
          <EmptyState icon="Sparkles" text={t(busy() ? "studioWorking" : "ux.rebuild.promptStudioEmpty")} label="studio-empty" />
          {busy() ? <Progress accessibilityLabel="studio-results-progress" indeterminate trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1.5 w-1/3 rounded-full bg-primary" /> : null}
        </View>
      )}
    </View>
  );

  return (
    <Drawer
      open={studioOpen()}
      testID="studio-dialog"
      title={t("asset.promptStudio")}
      titleAccessibilityLabel="studio-dialog"
      closeLabel="studio-close"
      closeHint={t("common.close")}
      width={drawerWidth()}
      action={<View class="flex-row items-center gap-1.5">{result() ? <Badge text={result()!.engine} tone={result()!.engine === "llm" ? "ok" : "neutral"} /> : null}</View>}
      onClose={() => { studioOnUse.set(null); studioOpen.set(false); }}
    >
      <View class="min-h-0 min-w-0 flex-1" onLayout={(e) => drawerBodyWidth.set(e.bounds.size.width)}>
        {wide() ? (
          <ResizablePanelGroup axis="horizontal" accessibilityLabel="studio-split" handleAccessibilityLabel={t("asset.promptStudio")} handleClass="bg-border/80 hover:bg-primary/60" handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground/60" class="min-h-0 min-w-0 flex-1">
            <ResizablePanel size={340} minSize={280} maxSize={440} class="min-h-0 min-w-0 border-r border-border/70 pr-4">
              <Scroll class="min-h-0 flex-1" contentClass="py-1">{briefControls()}</Scroll>
            </ResizablePanel>
            <ResizablePanel minSize={320} class="min-h-0 min-w-0 pl-4">
              <Scroll accessibilityLabel="studio-content" class="min-h-0 flex-1" contentClass="py-1">{proposalsControls()}</Scroll>
            </ResizablePanel>
          </ResizablePanelGroup>
        ) : (
          <Scroll accessibilityLabel="studio-content" class="min-h-0 flex-1" contentClass="gap-4 py-1">
            {briefControls()}
            {proposalsControls()}
          </Scroll>
        )}
      </View>
    </Drawer>
  );
}
