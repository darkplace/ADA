import { Image, Scroll, Text, Video, View, effect, host, signal, untracked, windowSize } from "nsh";
import { Accordion, AccordionHeader, AccordionItem, AccordionPanel, AccordionTrigger, Button, Carousel, CarouselContent, CarouselItem, CarouselNext, CarouselPrevious, Collapsible, Input, Progress as NativeProgress, ResizablePanel, ResizablePanelGroup, Select, Toggle, ToggleGroup } from "nsh/base";
import { fmtBytes, fmtElapsed } from "../../format";
import { openPath } from "../../fsopen";
import { type AssetCategoryId, type Phase, type Saved, type Stage, ASSET_CATALOG, ASSET_TYPE_ICONS, CATEGORIES, DEFAULT_ASSET_STYLE, MAX_PROMPT_CHARS, RECENT_MAX, activePreset, activeType, assetCategoryById, batchProgress, blocker, canGenerate, cancel, cancelNotice, cancelling, chooseCatalogCategory, chooseCatalogType, closeStudio, countChoice, draft, elapsedMs, failure, generate, isSpeech, openGeneratorForType, phase, pickedRecent, previewError, projectImages, projectStyle, promptId, promptOverride, promptText, queuePosition, recentFailed, refreshWorkflows, saveProjectStyle, saved, seed, selectCategory, selectWorkflow, selectedCategory, selectedTypeId, selectedWorkflow, selectedWorkflowEntry, similarResult, sourceAssetId, stage, studioOpen, styleSaving, tileCheck, useSavedAsSource, variationResult, workflowEngine, workflowNeedsSource, workflowReason, workflowStartsOnDemand, workflows } from "../../generate";
import { GLYPH_SIZE, Glyph, GlyphTile, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import { library, openViewerAsset, refreshLibrary, requestedViewerAsset, thumbOf, uploadMedia } from "../../library";
import { ModelViewer } from "../../ModelViewer";
import { panelState } from "../../panels";
import {
  paidBusy,
  paidError,
  paidHiggsfield,
  paidResult,
  paidSfx,
  paidSpeech,
  providerKeyring,
  providers,
  refreshProviders,
  type Provider,
} from "../../paid-media";
import { familyForPreset } from "../../prompt-studio";
import { DEFAULT_SLICE, recipeView, requestRecipe, saveSlice, setSliceInset } from "../../recipe";
import { prepareSlicePreview } from "../../slice-preview";
import { animated, selectedProject as currentProject, go, openProjectCreate, openStudio, screen, selectProject, settingsSection, snapshot, t, viewerUiKitMode } from "../../store";
import {
  chooseTranscribeAsset,
  copyTranscript,
  transcribe,
  transcribeAssetId,
  transcribeAudios,
  transcribeCopied,
  transcribeFailure,
  transcribePhase,
  transcribeText,
} from "../../transcribe";
import { openUiKit, syncUiKitProjectAssets } from "../../ui-kit";
import { NumberStepField, SearchableSelect, SelectTrigger, SegmentedChoice, selectItem, selectPopup } from "../../ui/inputs";
import { ActionButton, ActionToolbar, DISABLED, FOCUS, fullTip, IconButton, InfoHint, buttonFilled, round, scopedTrack, Tip } from "../../ui/kit";
import { type BadgeToneName, Badge, card, EmptyState, ErrorBanner } from "../../ui/surfaces";
import { openPromptStudio } from "../PromptStudio";
import { NoContext } from "./parts";

const finalPromptOpen = signal(false);
const advancedOpen = signal(false);
const dockKindFilter = signal<"all" | "ui" | "motion" | "audio" | "3d">("all");

const PHASE_KEYS: Record<Exclude<Phase, "generating">, string> = { empty: "generateStateEmpty", done: "generateStateDone", error: "generateStateError", cancelled: "state.cancelled" };
const STAGE_KEYS: Record<Stage, string> = { sending: "generateStateSending", accepted: "generateStateAccepted", queued: "generateStateQueued", running: "trace.running" };
const CATEGORY_TONES: Record<string, GlyphTone> = { ui: "primary", characters: "violet", objects: "warning", "3d": "violet", environment: "success", effects: "rose", edit: "primary", motion: "violet", audio: "success" };
const ENGINE_PHASES = { stopped: { label: "bu_stopped", tone: "neutral" }, starting: { label: "integrations.local.state.starting", tone: "warning" }, ready: { label: "common.ready", tone: "success" }, error: { label: "integrations.local.state.error", tone: "bad" } } as const;
const POPUP = () => selectPopup();
const ITEM = () => selectItem();

const fill = (key: string, values: Record<string, string>) => Object.entries(values).reduce((text, [n, v]) => text.replace(`{${n}}`, v), t(key));
const categoryTone = (id: string): GlyphTone => CATEGORY_TONES[id] ?? "primary";
function stateMark(): { icon: IconName; tone: BadgeToneName } {
  if (phase() === "generating") return { icon: "Loader2", tone: "primary" };
  if (phase() === "done") return { icon: "Check", tone: "success" };
  if (phase() === "error") return { icon: "TriangleAlert", tone: "bad" };
  return { icon: phase() === "cancelled" ? "CircleSlash" : "Circle", tone: "neutral" };
}
const stateLabel = () => (phase() === "generating" ? t(STAGE_KEYS[stage()]) : t(PHASE_KEYS[phase() as Exclude<Phase, "generating">]));

const goViewer = (assetId: string) => {
  if (screen() === "studio" || screen() === "explore") { requestedViewerAsset.set(assetId); openStudio("media"); }
  else { closeStudio(); openViewerAsset(assetId); }
};
const goUiKit = (projectId: string) => {
  if (projectId) openUiKit(projectId);
  else { viewerUiKitMode.set(true); openStudio("media"); }
};

function visibleWorkflows() {
  const cat = selectedCategory();
  const filtered = workflows().filter((w) =>
    cat === "audio" ? w.category === "audio" || w.id === "acestep-audio" :
    cat === "3d" ? w.category === "model" || w.category === "3d" || w.id === "hunyuan3d-glb" :
    cat === "motion" ? w.category === "video" || w.category === "motion" || w.id === "wan-t2v" :
    cat === "edit" ? w.category === "edit" || w.needsImage === true :
    !w.category || w.category === "images",
  );
  return filtered.length > 0 ? filtered : workflows();
}

function unifiedEngineStatus(): { text: string; tone: BadgeToneName; icon: IconName } {
  if (phase() !== "empty") {
    const m = stateMark();
    return { text: stateLabel(), tone: m.tone, icon: m.icon };
  }
  const engineId = (isSpeech() ? "piper" : "comfyui") as "comfyui" | "piper";
  const s = snapshot().engineLifecycle?.[engineId];
  if (s?.state === "error") return { text: t(ENGINE_PHASES.error.label), tone: "bad", icon: "TriangleAlert" };
  if (s?.state === "starting") return { text: t(ENGINE_PHASES.starting.label), tone: "warning", icon: "Loader2" };
  if (s?.state === "stopped") return { text: t(ENGINE_PHASES.stopped.label), tone: "neutral", icon: "Circle" };
  if (s?.state === "ready" || (!isSpeech() && workflowEngine() === "ok") || (isSpeech() && blocker() === null)) {
    return { text: t("common.ready"), tone: "success", icon: "Check" };
  }
  return { text: t(workflowEngine() === "loading" ? "common.ready" : ENGINE_PHASES.stopped.label), tone: "neutral", icon: "Circle" };
}

function StatusStrip() {
  const engineId = () => (isSpeech() ? "piper" : "comfyui") as "comfyui" | "piper";
  const engineStatus = () => snapshot().engineLifecycle?.[engineId()];
  const unifiedStatus = () => unifiedEngineStatus();
  const wfEntry = () => selectedWorkflowEntry();
  const isUnavailable = () => !workflowStartsOnDemand() && workflowEngine() === "ok" && wfEntry() !== null && !wfEntry()!.available;
  const missingModels = () => (!workflowStartsOnDemand() ? (wfEntry()?.missing ?? []) : []);

  return (
    <View class="gap-2" accessibilityLabel="generate-status-bar">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row items-center gap-1.5" accessibilityLabel={`engine-status-${engineId()}`}>
          <Badge text={unifiedStatus().text} tone={unifiedStatus().tone} icon={unifiedStatus().icon} />
          {engineStatus()?.startedByAda ? <ActionButton small icon="CircleStop" label={t("panel.stop")} accessibilityLabel={`engine-stop-${engineId()}`} disabled={engineStatus()?.busy === true || engineStatus()?.state === "starting"} onPress={() => host.post("generate.engine.stop", { id: engineId() })} /> : null}
          <InfoHint label={t("asset.local")} text={t("ux.hint.generateLocalEngine")} />
        </View>
      </View>
      {!isSpeech() ? (
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">{t("viewer.workflow")}</Text>
          <View class="flex-row items-center gap-1.5">
            <View class="min-w-0 flex-1">
              <Select
                accessibilityLabel="generate-workflow-select" searchable searchPlaceholder={t("examples.cloudSearch")} value={selectedWorkflow()}
                items={visibleWorkflows().map((w) => ({ value: w.id, title: w.label }))} disabled={phase() === "generating"}
                onChange={(e) => { if (e.value !== null) selectWorkflow(e.value); }}
                popupClass={POPUP()} itemClass={ITEM()} searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`}
                trigger={<SelectTrigger compact value={wfEntry()?.label ?? ""} disabled={phase() === "generating"} />}
              />
            </View>
            <IconButton icon="RefreshCw" label={t("common.refresh", "refreshAction")} hint={t("common.refresh", "refreshAction")} size={GLYPH_SIZE.action} disabled={phase() === "generating"} onPress={refreshWorkflows} />
          </View>
        </View>
      ) : null}
      {!isSpeech() && workflowReason() !== null ? (
        <View class="flex-row flex-wrap items-center gap-1.5" accessibilityLabel="generate-workflow-status">
          {isUnavailable() ? <Badge text={t("builder.settings.unavailable")} tone="bad" /> : null}
          <Text accessibilityLabel="generate-workflow-reason" class="min-w-0 flex-1 font-mono text-xs text-muted-foreground">{isUnavailable() && missingModels().length > 0 ? missingModels().join(" · ") : workflowReason()}</Text>
        </View>
      ) : null}
    </View>
  );
}

function ProjectSelectBanner() {
  const projects = () => snapshot().projects;
  return (
    <View accessibilityLabel="generate-no-project" class={`gap-2.5 border border-warning/40 bg-warning/10 p-3 ${round("card")}`}>
      <View class="flex-row items-center gap-2">
        <Glyph name="FolderKanban" size={GLYPH_SIZE.action} tone="warning" />
        <Text class="min-w-0 flex-1 text-xs font-medium text-foreground">{t("builder.noProject")}</Text>
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        {projects().length > 0 ? (
          <View class="min-w-0 flex-1">
            <Select
              accessibilityLabel="generate-project-select"
              searchable
              searchPlaceholder={t("examples.cloudSearch")}
              value={null}
              placeholder={t("nav.projects")}
              items={projects().map((p) => ({ value: p.id, title: p.name }))}
              onChange={(e) => { if (e.value !== null) selectProject(e.value); }}
              popupClass={POPUP()}
              itemClass={ITEM()}
              searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`}
              trigger={<SelectTrigger compact value="" placeholder={t("nav.projects")} />}
            />
          </View>
        ) : null}
        <ActionButton
          small
          primary={projects().length === 0}
          icon="Plus"
          label={t("nav.newProject")}
          accessibilityLabel="generate-new-project"
          onPress={() => { closeStudio(); go("projects"); openProjectCreate(); }}
        />
      </View>
    </View>
  );
}

function CatalogBrowser() {
  const cat = () => assetCategoryById((selectedCategory() as AssetCategoryId) || "ui");
  const types = () => cat().types;
  const currentType = () => activeType() ?? types()[0] ?? null;

  return (
    <View class="gap-2" accessibilityLabel="generate-catalog">
      <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
        {t("ux.v2.studio.createHeading")}
      </Text>
      <View class="flex-row gap-2">
        <View class="min-w-0 flex-1">
          <Select
            accessibilityLabel="generate-catalog-category"
            value={cat().id}
            disabled={phase() === "generating"}
            items={ASSET_CATALOG.map((entry) => ({ value: entry.id, title: t(entry.labelKey) }))}
            onChange={(e) => { if (e.value !== null) chooseCatalogCategory(e.value as AssetCategoryId); }}
            popupClass={POPUP()}
            itemClass={ITEM()}
            trigger={<SelectTrigger compact icon={cat().icon} iconTone={categoryTone(cat().id)} value={t(cat().labelKey)} disabled={phase() === "generating"} />}
          />
        </View>
        <View class="min-w-0 flex-1">
          <Select
            accessibilityLabel="generate-catalog-type"
            value={selectedTypeId() ?? types()[0]?.id ?? ""}
            disabled={phase() === "generating"}
            items={types().map((entry) => ({ value: entry.id, title: t(entry.labelKey) }))}
            onChange={(e) => { if (e.value !== null) chooseCatalogType(e.value); }}
            popupClass={POPUP()}
            itemClass={ITEM()}
            trigger={
              <SelectTrigger
                compact
                icon={ASSET_TYPE_ICONS[currentType()?.id ?? ""] ?? cat().icon}
                iconTone={categoryTone(cat().id)}
                value={activeType() ? t(activeType()!.labelKey) : (types()[0] ? t(types()[0]!.labelKey) : t(cat().labelKey))}
                disabled={phase() === "generating"}
              />
            }
          />
        </View>
      </View>
      <View class="flex-row items-center gap-2">
        <Text class="line-clamp-1 min-w-0 flex-1 text-xs text-muted-foreground">
          {activeType()?.kind === "model" ? t("asset.meshHint") : t(cat().hintKey)}
        </Text>
        {activeType()?.slice ? <Badge text={t("asset.badge.slice")} tone="info" /> : null}
      </View>
    </View>
  );
}

function PromptControls() {
  const preset = () => activePreset();
  const type = () => activeType();

  return (
    <View class="gap-2.5">
      <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-2">
        <Text class="min-w-0 flex-1 text-xs font-medium text-foreground">
          {isSpeech() ? t("asset.speechText") : type()?.id === "music-acestep" ? t("ux.generateMusicPrompt") : type()?.kind === "model" ? t("viewer.prompt") : type() ? t("asset.promptLabel") : t("viewer.prompt")}
        </Text>
        {!isSpeech() ? (
          <ActionButton
            icon="Sparkles"
            small
            label={t("ux.v2.studio.improvePrompt")}
            accessibilityLabel="generate-toolbar-prompt-studio"
            onPress={() =>
              openPromptStudio({
                brief: draft(),
                ...(preset() ? { family: familyForPreset(preset()!.id), presetId: preset()!.id } : {}),
                ...(selectedWorkflowEntry() !== null ? { workflow: selectedWorkflowEntry()!.label } : {}),
                style: projectStyle(),
                onUse: (p) => promptOverride.set(p),
              })
            }
          />
        ) : null}
      </View>

      <Input
        accessibilityLabel="generate-prompt"
        multiline
        maxLength={MAX_PROMPT_CHARS}
        value={draft()}
        onChange={(e) => { draft.set(e.value); if (promptOverride() !== "") promptOverride.set(""); }}
        placeholder={t(isSpeech() ? "asset.speechPlaceholder" : "asset.promptPlaceholder")}
        class={`min-h-[108px] w-full min-w-0 max-h-48 border border-border/80 bg-input p-2.5 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
      />

      {promptOverride() ? (
        <View class="flex-row items-center justify-between gap-2">
          <Badge text={t("asset.promptStudioOverride")} tone="info" />
          <Button accessibilityLabel="generate-clear-override" onPress={() => promptOverride.set("")} class={`px-2 py-0.5 hover:bg-accent ${round("chip")} ${FOCUS}`}>
            <Text class="text-xs text-muted-foreground">{t("asset.promptStudioTemplate")}</Text>
          </Button>
        </View>
      ) : null}

      {!isSpeech() && preset()?.examples?.length ? (
        <View class="gap-1" accessibilityLabel="generate-examples">
          {preset()!.examples!.slice(0, 3).map((ex) => (
            <Button
              accessibilityLabel={`generate-example ${ex}`}
              onPress={() => draft.set(ex)}
              class={`h-7 w-full flex-row items-center justify-start gap-1.5 border border-border/60 bg-input/40 px-2.5 hover:border-primary/40 hover:bg-accent/40 ${round("chip")} ${FOCUS}`}
            >
              <Glyph name="Sparkles" size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{ex}</Text>
            </Button>
          ))}
        </View>
      ) : null}
    </View>
  );
}

function Transcribe() {
  const audios = () => transcribeAudios();
  const selected = () => transcribeAssetId();
  const selectedAudio = () => audios().find((asset) => asset.id === selected()) ?? null;

  effect(() => {
    const list = audios();
    const id = transcribeAssetId();
    if (list.some((asset) => asset.id === id)) return;
    const next = list[0]?.id ?? "";
    if (next !== id) untracked(() => transcribeAssetId.set(next));
  });

  return (
    <View class={`gap-2 ${card()}`} accessibilityLabel="generate-transcribe-section">
      <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("assets.engineKind.audio")}</Text>
      {audios().length === 0 ? (
        <Text class="text-xs text-muted-foreground" accessibilityLabel="generate-transcribe-empty">{t("builder.mediaEmptyKind")}</Text>
      ) : (
        <View class="flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <Select
              accessibilityLabel="generate-transcribe-asset"
              searchable
              searchPlaceholder={t("examples.cloudSearch")}
              value={selected()}
              items={audios().map((asset) => ({ value: asset.id, title: asset.name }))}
              disabled={transcribePhase() === "waiting"}
              onChange={(e) => { if (e.value !== null) chooseTranscribeAsset(e.value); }}
              popupClass={POPUP()}
              itemClass={ITEM()}
              searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`}
              trigger={<SelectTrigger compact value={selectedAudio()?.name ?? ""} disabled={transcribePhase() === "waiting"} />}
            />
          </View>
          <ActionButton
            small
            icon="AudioLines"
            label={t("tui.layer.transcript")}
            accessibilityLabel="generate-transcribe"
            disabled={transcribePhase() === "waiting" || selected() === "" || currentProject() === null}
            onPress={() => transcribe()}
          />
        </View>
      )}
      {transcribePhase() === "waiting" ? (
        <View class="flex-row items-center gap-1.5" accessibilityLabel="generate-transcribe-waiting">
          <Glyph name="Loader2" size={GLYPH_SIZE.badge} tone="primary" />
          <Text class="text-xs text-muted-foreground">{t("trace.running")}</Text>
        </View>
      ) : null}
      {transcribePhase() === "error" && transcribeFailure() !== null ? (
        <View class="gap-1">
          <ErrorBanner compact label="generate-transcribe-error" text={transcribeFailure()!.message} />
          {transcribeFailure()!.url === null ? null : (
            <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="generate-transcribe-url">
              {fill("generateErrorUrl", { url: transcribeFailure()!.url ?? "" })}
            </Text>
          )}
          {transcribeFailure()!.code ? (
            <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="generate-transcribe-code">{transcribeFailure()!.code}</Text>
          ) : null}
        </View>
      ) : null}
      {transcribeText() !== null ? (
        <View class="gap-1.5 border-t border-border/50 pt-2" accessibilityLabel="generate-transcribe-result">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t("asset.result")}</Text>
            <ActionButton
              small
              icon={transcribeCopied() ? "Check" : "Copy"}
              label={transcribeCopied() ? t("notes.copied") : t("notes.copy")}
              accessibilityLabel="generate-transcribe-copy"
              onPress={() => void copyTranscript()}
            />
          </View>
          <Text class="min-w-0 max-w-full text-xs text-foreground" accessibilityLabel="generate-transcribe-text">{transcribeText() ?? ""}</Text>
        </View>
      ) : null}
    </View>
  );
}

const PROVIDER_KIND_LABELS: Record<string, string> = {
  speech: "builder.mediaSpeech",
  sfx: "assets.kind.sfx",
  image: "builder.mediaKind.image",
  video: "builder.mediaKind.video",
};

function providerKinds(provider: Provider): string[] {
  if (provider.id === "elevenlabs") return ["speech", "sfx"].filter((kind) => provider.kinds.includes(kind));
  if (provider.id === "higgsfield") return ["image", "video"].filter((kind) => provider.kinds.includes(kind));
  return [];
}

function startProvider(provider: Provider, kind: string): void {
  const projectId = currentProject()?.id ?? null;
  if (provider.id === "elevenlabs" && kind === "speech") {
    paidSpeech(projectId, draft());
    return;
  }
  if (provider.id === "elevenlabs" && kind === "sfx") {
    paidSfx(projectId, draft());
    return;
  }
  if (provider.id === "higgsfield" && (kind === "image" || kind === "video")) {
    paidHiggsfield(projectId, draft(), kind);
  }
}

function AdvancedOptions() {
  const type = () => activeType();
  const images = () => [{ value: "", title: projectImages().length === 0 ? t("media.noSource") : t("media.pickSource"), disabled: projectImages().length === 0 }, ...projectImages().map((a) => ({ value: a.id, title: a.name }))];
  const sourceTitle = () => images().find((i) => i.value === sourceAssetId())?.title ?? images()[0]?.title ?? "";
  const engineStatus = () => unifiedEngineStatus();

  return (
    <Accordion value={advancedOpen() ? ["advanced"] : []} onChange={(e) => advancedOpen.set(e.value.includes("advanced"))} accessibilityLabel="generate-advanced">
      <AccordionItem value="advanced" class={`overflow-hidden border border-border/70 ${round("control")}`}>
        <AccordionHeader level={3}>
          <AccordionTrigger accessibilityLabel="generate-advanced-toggle" class={`w-full flex-row items-center gap-2 px-3 py-2 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}>
            <Glyph name={advancedOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
            <Glyph name="Settings2" size={GLYPH_SIZE.nav} tone="neutral" />
            <Text class="min-w-0 flex-1 text-xs font-medium text-foreground">{t("asset.advanced")}</Text>
            <Badge text={engineStatus().text} tone={engineStatus().tone} icon={engineStatus().icon} />
          </AccordionTrigger>
        </AccordionHeader>
        <AccordionPanel reveal accessibilityLabel={t("asset.advanced")}>
          {advancedOpen() ? (
            <View class="gap-3.5 border-t border-border/60 p-3" accessibilityLabel="generate-advanced-body">
              <StatusStrip />

              {workflowNeedsSource() ? (
                <View class="gap-1.5 border-t border-border/50 pt-3" accessibilityLabel="generate-source">
                  <Text class="text-xs font-medium text-muted-foreground">{t("asset.sourceImage")}</Text>
                  <View class="flex-row items-center gap-1.5">
                    <View class="min-w-0 flex-1">
                      <Select
                        accessibilityLabel="generate-source-asset" searchable searchPlaceholder={t("examples.cloudSearch")} value={sourceAssetId()} items={images()} disabled={phase() === "generating"}
                        onChange={(e) => { if (e.value !== null) sourceAssetId.set(e.value); }} popupClass={POPUP()} itemClass={ITEM()}
                        trigger={<SelectTrigger compact value={sourceTitle()} disabled={phase() === "generating"} />}
                      />
                    </View>
                    <IconButton icon="Upload" label="generate-upload-source" hint={t("builder.mediaAdd")} disabled={phase() === "generating" || currentProject() === null} onPress={() => { const pid = currentProject()?.id; if (pid) uploadMedia(pid, true, (asset) => sourceAssetId.set(asset.id)); }} />
                  </View>
                  {sourceAssetId() === "" ? <Text class="text-xs text-warning">{t("asset.needSource")}</Text> : null}
                </View>
              ) : null}

              {type()?.kind === "image" ? (
                <View class="gap-1" accessibilityLabel="generate-count">
                  <Text class="text-xs font-medium text-muted-foreground">{t("asset.count")}</Text>
                  <SegmentedChoice small field="generate-count" value={countChoice()} disabled={phase() === "generating"} options={["1", "2", "4"]} onChange={(v) => countChoice.set(v as "1" | "2" | "4")} />
                </View>
              ) : null}

              <NumberStepField label={t("asset.seed")} hint={t("ux.hint.generateSeed")} accessibilityLabel="generate-seed" min={0} max={999999999} step={1} widthClass="w-full" placeholder={t("asset.seed")} value={seed() === "" ? null : Number(seed())} onChange={(val) => seed.set(val === null ? "" : String(Math.max(0, Math.round(val))))} />

              {type() === null || type()?.kind === "image" || type()?.kind === "video" ? (
                <View class="gap-1.5" accessibilityLabel="generate-style-body">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-xs font-medium text-muted-foreground">{t("asset.style")}</Text>
                    <ActionButton icon="Save" label={t("common.save")} accessibilityLabel="generate-style-save" small disabled={styleSaving() || currentProject() === null} onPress={() => { const pid = currentProject()?.id; if (pid) saveProjectStyle(pid, projectStyle()); }} />
                  </View>
                  <Input accessibilityLabel="generate-style-input" multiline value={projectStyle()} onChange={(e) => projectStyle.set(e.value.slice(0, 600))} placeholder={DEFAULT_ASSET_STYLE} class={`min-h-[56px] w-full border border-border/80 bg-input px-2.5 py-2 text-xs text-foreground ${FOCUS} ${round("control")}`} />
                </View>
              ) : null}

              {!isSpeech() ? (
                <Collapsible open={finalPromptOpen()} content={<Text class="border-t border-border/50 px-2.5 py-2 font-mono text-xs text-muted-foreground" accessibilityLabel="generate-final-prompt">{promptText()}</Text>}>
                  <Button accessibilityLabel="generate-final-prompt-toggle" onPress={() => finalPromptOpen.set(!finalPromptOpen())} class={`w-full flex-row items-center justify-between gap-2 border border-border/60 bg-background/40 px-2.5 py-1.5 hover:bg-accent ${round("control")} ${FOCUS}`}>
                    <View class="flex-row items-center gap-1.5">
                      <Glyph name={finalPromptOpen() ? "ChevronDown" : "ChevronRight"} size={12} tone="neutral" />
                      <Text class="text-xs font-medium text-foreground">{t("asset.promptStudioFinal")}</Text>
                    </View>
                    <Text class="font-mono text-xs tabular-nums text-muted-foreground">{String(promptText().length)}</Text>
                  </Button>
                </Collapsible>
              ) : null}

              <View class="gap-1 border-t border-border/50 pt-2.5" accessibilityLabel="generate-providers">
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-medium text-muted-foreground">{t("assets.title")}</Text>
                  <ActionButton small icon="RefreshCw" label={t("common.refresh", "refreshAction")} accessibilityLabel="generate-providers-refresh" onPress={refreshProviders} />
                </View>
                {providers().length === 0 ? (
                  <Text class="text-xs text-muted-foreground" accessibilityLabel="generate-providers-empty">{providerKeyring() === "unavailable" ? t("assets.encryption") : t("settings.checking", "integrationCheck")}</Text>
                ) : providers().map((p) => {
                  const kinds = p.ready ? providerKinds(p) : [];
                  return (
                    <View class="gap-1.5 border-t border-border/50 py-1.5" accessibilityLabel={`generate-provider-${p.id}`}>
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="text-xs font-medium text-foreground">{p.label}</Text>
                        <Badge text={t(p.ready ? "common.ready" : "common.notReady")} tone={p.ready ? "ok" : "bad"} />
                      </View>
                      {p.ready ? (kinds.length > 0 ? (
                        <View class="flex-row flex-wrap items-center gap-1.5">
                          {kinds.map((kind) => (
                            <ActionButton
                              small
                              icon="Sparkles"
                              label={t(PROVIDER_KIND_LABELS[kind] ?? "panel.generate")}
                              accessibilityLabel={`generate-provider-${p.id}-${kind}`}
                              disabled={paidBusy() !== null || currentProject() === null || draft().trim() === ""}
                              onPress={() => startProvider(p, kind)}
                            />
                          ))}
                        </View>
                      ) : null) : (
                        <Text class="text-xs text-muted-foreground" accessibilityLabel={`generate-provider-key-${p.id}`}>
                          {fill("main.error.mediaNoKey", { provider: p.label })}
                        </Text>
                      )}
                    </View>
                  );
                })}
                {paidBusy() !== null ? (
                  <View class="flex-row items-center gap-1.5 border-t border-border/50 pt-1.5" accessibilityLabel="generate-paid-busy">
                    <Glyph name="Loader2" size={GLYPH_SIZE.badge} tone="primary" />
                    <Text class="text-xs text-muted-foreground">{t("trace.running")}</Text>
                  </View>
                ) : null}
                {paidResult() !== null ? (
                  <View class="gap-0.5 border-t border-border/50 pt-1.5" accessibilityLabel={`generate-provider-result-${paidResult()!.provider}`}>
                    <Text class="text-xs font-medium text-muted-foreground">{t("asset.result")}</Text>
                    <Text class="font-mono text-xs text-foreground">{paidResult()!.path || paidResult()!.name}</Text>
                  </View>
                ) : null}
                {paidError() !== null ? (
                  <ErrorBanner compact label={`generate-provider-error-${paidError()!.provider || "media"}`} text={paidError()!.message} />
                ) : null}
              </View>
            </View>
          ) : null}
        </AccordionPanel>
      </AccordionItem>
    </Accordion>
  );
}

function PrimaryAction() {
  const needsSourceBlocker = () => blocker() === "media.noSource" || blocker() === "media.pickSource";
  const showSettingsLink = () =>
    isSpeech() || (blocker() !== "media.noSource" && blocker() !== "media.pickSource" && blocker() !== "generateNoProject" && blocker() !== "generateNoFolder");

  return (
    <View class="gap-2.5" accessibilityLabel="generate-actions">
      {blocker() ? (
        <View class={`flex-row items-center gap-2 border border-warning/40 bg-warning/10 px-3 py-2 ${round("control")}`} accessibilityLabel="generate-blocker">
          <Glyph name="TriangleAlert" size={GLYPH_SIZE.action} tone="warning" />
          <Text class="min-w-0 flex-1 text-xs text-foreground">{t(blocker() ?? "")}</Text>
          {needsSourceBlocker() ? (
            <ActionButton small icon="Image" label={t("asset.sourceImage")} accessibilityLabel="generate-open-source" onPress={() => advancedOpen.set(true)} />
          ) : showSettingsLink() ? (
            <ActionButton small icon="Settings2" label={t("assets.title")} accessibilityLabel="generate-open-assets" onPress={() => { closeStudio(); go("settings"); settingsSection.set("assets"); }} />
          ) : null}
        </View>
      ) : null}
      <View class="flex-row items-center gap-2">
        <Button
          accessibilityLabel="generate-go"
          disabled={!canGenerate()}
          onPress={generate}
          class={`${buttonFilled()} flex-1 ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED}`}
        >
          <Glyph name="Wand2" size={GLYPH_SIZE.section} color="primary-foreground" />
          <Text class="text-sm font-medium text-primary-foreground">{t("panel.generate")}</Text>
        </Button>
        {phase() === "generating" && !isSpeech() ? (
          <ActionButton icon="CircleStop" label={t("common.cancel")} accessibilityLabel="generate-cancel" disabled={cancelling()} onPress={cancel} />
        ) : null}
      </View>
    </View>
  );
}

function Result(props: { wide?: boolean; availableWidth?: number }) {
  effect(() => {
    const s = saved();
    const pid = currentProject()?.id ?? null;
    if (!s?.assetId || !pid || !activePreset()?.slice) return;
    requestRecipe(pid, s.assetId);
    untracked(() => { if (s.kind !== "audio" && s.kind !== "video" && s.kind !== "model") prepareSlicePreview(pid, s.assetId!, s.bytes, true); });
  });
  const maxHeight = () => (props.wide ? 320 : 176);
  const width = () => Math.max(120, Math.min(560, (props.availableWidth ?? panelState().width) - 48));
  const height = () => { const sw = saved()?.width ?? 0; const sh = saved()?.height ?? 0; return Math.min(maxHeight(), sw > 0 && sh > 0 ? Math.round((width() * sh) / sw) : width()); };
  const libAsset = () => library().assets.find((a) => a.id === saved()?.assetId || a.path === saved()?.path);
  const previewSrc = () => (libAsset() ? thumbOf(libAsset()!) : "");
  const isImageResult = () => saved() !== null && (saved()?.kind === undefined || saved()?.kind === "image");
  const slice = () => recipeView()?.slice ?? DEFAULT_SLICE;

  return (
    <View class="w-full gap-2.5" accessibilityLabel="generate-done">
      <View class="flex-row items-center gap-2"><Glyph name="Check" size={GLYPH_SIZE.action} tone="success" /><Text class="text-xs font-medium text-muted-foreground">{t("asset.result")}</Text></View>
      {previewError() !== null ? (
        <Text class="text-xs text-destructive" accessibilityLabel="generate-preview-error">{previewError() ?? ""}</Text>
      ) : saved()?.kind === "model" && saved()?.assetId ? (
        <View class={`h-48 overflow-hidden border border-border/60 ${round("card")}`} accessibilityLabel="generate-model"><ModelViewer projectId={currentProject()?.id} assetId={saved()?.assetId} /></View>
      ) : saved()?.kind === "video" ? (
        <Video accessibilityLabel="generate-video" src={saved()?.path ?? ""} controls paused={false} repeat muted class={`w-full bg-muted/30 ${round("control")}`} style={{ height: maxHeight() }} />
      ) : saved()?.kind === "audio" ? (
        <View class={`flex-row items-center gap-2 bg-muted/30 px-2 py-3 ${round("control")}`} accessibilityLabel="generate-audio"><Glyph name="AudioLines" size={GLYPH_SIZE.action} tone="primary" /><Text class="min-w-0 flex-1 truncate text-xs text-foreground">{saved()?.name ?? ""}</Text></View>
      ) : previewSrc() !== "" ? (
        <Image accessibilityLabel="generate-preview" src={previewSrc()} style={{ width: width(), height: height(), objectFit: "contain" }} class={`bg-muted/30 ${round("control")}`} onError={(e) => previewError.set(e.message)} />
      ) : (
        <View class={`items-center justify-center bg-muted/30 ${round("control")}`} style={{ width: width(), height: height() }} accessibilityLabel="generate-preview"><Glyph name="Images" size={24} color="muted-foreground" /></View>
      )}
      <Text class="font-mono text-xs text-foreground" accessibilityLabel="generate-path">{saved()?.path ?? ""}</Text>
      <Text class="font-mono text-xs tabular-nums text-muted-foreground" accessibilityLabel="generate-info">
        {saved()?.kind === "audio" ? fmtBytes(saved()?.bytes ?? 0) : fill("generateInfo", { width: String(saved()?.width ?? 0), height: String(saved()?.height ?? 0), size: fmtBytes(saved()?.bytes ?? 0) })}
      </Text>
      {promptId() ? <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="generate-prompt-id">{fill("generateJob", { id: promptId() ?? "" })}</Text> : null}
      <ActionToolbar accessibilityLabel="generate-result-actions" class="flex-row flex-wrap items-center gap-1.5">
        {currentProject() && activeType()?.kind !== "model" ? <ActionButton icon="LayoutTemplate" label={t("kit.title")} accessibilityLabel="generate-result-ui-kit" primary small onPress={() => goUiKit(currentProject()?.id ?? "")} /> : null}
        {isImageResult() && saved()?.assetId ? <ActionButton icon="Wand2" label={t("asset.variation")} accessibilityLabel="generate-result-variation" small onPress={variationResult} /> : null}
        {isImageResult() && saved()?.assetId && activePreset() ? <ActionButton icon="Sparkles" label={t("asset.similar")} accessibilityLabel="generate-result-similar" small onPress={similarResult} /> : null}
        {isImageResult() && saved()?.assetId ? <ActionButton icon="Image" label={t("asset.reference")} accessibilityLabel="generate-result-reference" small onPress={useSavedAsSource} /> : null}
        {saved()?.assetId ? <ActionButton icon="Eye" label={t("ux.v2.studio.openViewer")} accessibilityLabel="generate-result-viewer" small onPress={() => goViewer(saved()!.assetId!)} /> : null}
        {saved()?.path ? <ActionButton icon="ExternalLink" label={t("work.open")} accessibilityLabel="generate-result-open-external" small onPress={() => openPath("viewer", saved()!.path)} /> : null}
      </ActionToolbar>
      {activePreset()?.slice && saved()?.assetId && isImageResult() ? (
        <View class="gap-2 border-t border-border/60 pt-2" accessibilityLabel="generate-slice-editor">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t("asset.slice")}</Text>
            <ActionButton icon="Save" label={t("common.save")} accessibilityLabel="generate-slice-save" small disabled={recipeView()?.saving === true || recipeView()?.loading === true} onPress={() => { const pid = currentProject()?.id; const aid = saved()?.assetId; if (pid && aid) saveSlice(pid, aid, slice()); }} />
          </View>
          <View class="grid grid-cols-2 gap-1.5">
            {([["left", "L"], ["top", "T"], ["right", "R"], ["bottom", "B"]] as const).map(([key, short]) => (
              <NumberStepField accessibilityLabel={`generate-slice ${key}`} min={0} max={512} step={4} widthClass="w-full" value={slice()[key]} prefix={<Text class="shrink-0 ps-2 pe-1 font-mono text-xs text-muted-foreground">{short}</Text>} onChange={(val) => { if (val !== null) setSliceInset(key, String(Math.max(0, Math.min(512, Math.round(val))))); }} />
            ))}
          </View>
        </View>
      ) : null}
      {(activePreset()?.tile === true || activePreset()?.family === "terrain") && isImageResult() && saved()?.path ? (
        <View class="gap-1" accessibilityLabel="generate-tile-section">
          <ActionButton icon="Grid3x3" label={t("asset.tileCheck")} accessibilityLabel="generate-tile-toggle" small onPress={() => tileCheck.set(!tileCheck())} />
          {tileCheck() && previewSrc() !== "" ? (
            <View class={`gap-px overflow-hidden border border-border/60 ${round("control")}`} accessibilityLabel="generate-tile-grid">
              {[0, 1, 2].map(() => <View class="flex-row" style={{ gap: 1 }}>{[0, 1, 2].map(() => <Image src={previewSrc()} style={{ width: 64, height: 64, objectFit: "cover" }} />)}</View>)}
            </View>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

function recentItems(): Saved[] {
  const assets = library().projectId === currentProject()?.id ? library().assets : [];
  return [...assets].filter((a) => ["image", "video", "audio", "model"].includes(a.kind)).sort((a, b) => b.mtime - a.mtime).slice(0, RECENT_MAX)
    .map((a) => ({ assetId: a.id, path: a.path, promptId: a.id, bytes: a.size, width: 0, height: 0, name: a.name, kind: a.kind }));
}

function Recent(props: { availableWidth?: number; embedded?: boolean }) {
  const picked = () => recentItems().find((i) => i.path === pickedRecent()) ?? null;
  const side = () => (props.availableWidth && props.availableWidth >= 320 ? 68 : 56);
  return (
    <View class="gap-2" accessibilityLabel="generate-recent-section">
      {recentItems().length === 0 ? (
        <><Text class="text-xs font-medium text-muted-foreground">{t(props.embedded ? "ux.v2.studio.localOutputs" : "asset.recent")}</Text><Text class="text-xs text-muted-foreground" accessibilityLabel="generate-recent-empty">{t("asset.generatorEmpty")}</Text></>
      ) : (
        <Carousel accessibilityLabel="generate-recent-carousel" class="w-full gap-1.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t(props.embedded ? "ux.v2.studio.localOutputs" : "asset.recent")}</Text>
            <View class="flex-row items-center gap-1">
              <CarouselPrevious accessibilityLabel="generate-recent-prev" class={`size-6 items-center justify-center border border-border/70 bg-card hover:bg-accent ${round("control")} ${FOCUS}`}><Glyph name="ChevronLeft" size={12} tone="neutral" /></CarouselPrevious>
              <CarouselNext accessibilityLabel="generate-recent-next" class={`size-6 items-center justify-center border border-border/70 bg-card hover:bg-accent ${round("control")} ${FOCUS}`}><Glyph name="ChevronRight" size={12} tone="neutral" /></CarouselNext>
            </View>
          </View>
          <CarouselContent accessibilityLabel="generate-recent-grid" class="flex-row gap-1.5">
            {recentItems().map((item) => {
              const libAsset = () => library().assets.find((a) => a.id === item.assetId || a.path === item.path);
              const thumb = () => (libAsset() ? thumbOf(libAsset()!) : "");
              return (
                <CarouselItem accessibilityLabel={item.name || item.path} class="shrink-0">
                  <Tip tip={fullTip(item.name || item.path)}>
                    <Button accessibilityLabel={`generate-recent ${item.path}`} onPress={() => pickedRecent.set(pickedRecent() === item.path ? null : item.path)} class={`overflow-hidden border bg-muted/30 hover:bg-accent ${pickedRecent() === item.path ? "border-primary" : "border-border/60"} ${FOCUS} ${round("control")}`} style={{ width: side(), height: side() }}>
                      {recentFailed()[item.path] ? <View class="items-center justify-center" style={{ width: side() - 2, height: side() - 2 }}><Glyph name="ImageOff" size={GLYPH_SIZE.action} color="muted-foreground" /></View> :
                        thumb() !== "" ? <Image src={thumb()} style={{ width: side() - 2, height: side() - 2, objectFit: "contain" }} onError={(e) => recentFailed.set({ ...recentFailed(), [item.path]: e.message })} /> :
                        <View class="items-center justify-center" style={{ width: side() - 2, height: side() - 2 }}><Glyph name={item.kind === "video" ? "Film" : item.kind === "model" ? "Box" : item.kind === "audio" ? "AudioLines" : "Images"} size={14} color="muted-foreground" /></View>}
                    </Button>
                  </Tip>
                </CarouselItem>
              );
            })}
          </CarouselContent>
        </Carousel>
      )}
      {picked() ? (
        <View class={`gap-2 ${card()}`} accessibilityLabel="generate-recent-detail">
          <Text class="line-clamp-2 min-w-0 max-w-full font-mono text-xs text-foreground">{picked()!.path}</Text>
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtBytes(picked()!.bytes)}</Text>
          <ActionToolbar accessibilityLabel="generate-recent-actions" class="flex-row flex-wrap items-center gap-1.5">
            {currentProject() && picked()!.kind === "image" ? <ActionButton small icon="LayoutTemplate" label={t("kit.title")} accessibilityLabel="generate-recent-uikit" onPress={() => goUiKit(currentProject()!.id)} /> : null}
            {picked()!.assetId ? <ActionButton small icon="Eye" label={t("ux.v2.studio.openViewer")} accessibilityLabel="generate-recent-viewer" onPress={() => goViewer(picked()!.assetId!)} /> : null}
            <ActionButton small icon="ExternalLink" label={t("work.open")} accessibilityLabel="generate-recent-open-external" onPress={() => openPath("viewer", picked()!.path)} />
          </ActionToolbar>
        </View>
      ) : null}
    </View>
  );
}

function PreviewStage(props: { wide: boolean; availableWidth?: number }) {
  return (
    <View class={props.wide ? `min-h-[340px] w-full items-center justify-center border border-border/70 bg-background/50 p-6 ${round("card")}` : "w-full gap-3"}>
      {phase() === "empty" ? <EmptyState icon="Wand2" text={t("asset.generatorLede")} label="generate-empty" /> : null}
      {phase() === "generating" ? (
        <View class="w-full gap-2" accessibilityLabel="generate-progress">
          <View class="flex-row items-center gap-2"><Glyph name="Loader2" size={GLYPH_SIZE.action} tone="primary" /><Text class="text-sm text-foreground" accessibilityLabel="generate-stage">{batchProgress() ? `${stateLabel()} ${batchProgress()}` : stateLabel()}</Text></View>
          <NativeProgress indeterminate accessibilityLabel="generate-progress-bar" trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1.5 w-1/3 rounded-full bg-primary" />
          {elapsedMs() !== null ? <Text class="font-mono text-xs tabular-nums text-muted-foreground" accessibilityLabel="generate-elapsed">{fill("generateElapsed", { time: fmtElapsed(elapsedMs() ?? 0) })}</Text> : null}
          {queuePosition() !== null ? <Text class="font-mono text-xs tabular-nums text-muted-foreground" accessibilityLabel="generate-queue-position">{fill("generateQueuePosition", { position: String(queuePosition() ?? 0) })}</Text> : null}
          {cancelNotice() ? <ErrorBanner label="generate-cancel-failed" compact text={fill("generateCancelFailed", { message: cancelNotice()?.message ?? "" })} /> : null}
        </View>
      ) : null}
      {phase() === "done" ? <Result wide={props.wide} availableWidth={props.availableWidth} /> : null}
      {phase() === "error" ? (
        <View class="w-full gap-2" accessibilityLabel="generate-error">
          <ErrorBanner label="generate-error-cause" compact text={failure()?.message ?? ""} />
          {failure()?.code ? <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="generate-error-code">{failure()!.code}</Text> : null}
          <View class="self-start"><ActionButton icon="RotateCcw" label={t("app.viewErrorRetry")} accessibilityLabel="generate-retry" primary disabled={!canGenerate()} onPress={generate} /></View>
        </View>
      ) : null}
      {phase() === "cancelled" ? <View class="w-full flex-row items-center gap-2" accessibilityLabel="generate-cancelled"><Glyph name="CircleSlash" size={GLYPH_SIZE.action} tone="neutral" /><Text class="text-sm text-foreground">{t("event.cancelled")}</Text></View> : null}
    </View>
  );
}

export function GenerateComposer(props?: { embedded?: boolean }) {
  const track = scopedTrack();
  const composerWidth = signal<number | null>(null);
  const stageWidth = signal<number | null>(null);
  const studioWide = () => (composerWidth() !== null ? composerWidth()! >= 820 : windowSize().width >= 820);

  const makeBlocks = () => (
    <>
      {currentProject() === null ? <ProjectSelectBanner /> : null}
      <CatalogBrowser />
      <PromptControls />
      <Transcribe />
      <AdvancedOptions />
      <PrimaryAction />
    </>
  );

  return (
    <View class="min-h-0 flex-1" onLayout={(e) => composerWidth.set(e.bounds.size.width)} accessibilityLabel="panel-body-generate" ref={track("dock-body:generate")}>
      {studioWide() ? (
        <ResizablePanelGroup axis="horizontal" class="min-h-0 flex-1" handleClass="w-px bg-border/70 hover:bg-primary/60" handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground/60" handleAccessibilityLabel={t("asset.generator")}>
          <ResizablePanel size={380} minSize={320} maxSize={480} class="min-h-0 min-w-0 border-r border-border/60">
            <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-4 p-5">
              {makeBlocks()}
            </Scroll>
          </ResizablePanel>
          <ResizablePanel minSize={300} class="min-h-0 min-w-0 bg-background/30">
            <View class="min-h-0 flex-1" onLayout={(e) => stageWidth.set(e.bounds.size.width)}>
              <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-5 p-6">
                <PreviewStage wide availableWidth={stageWidth() ?? undefined} />
                <Recent availableWidth={stageWidth() ?? undefined} embedded={props?.embedded} />
              </Scroll>
            </View>
          </ResizablePanel>
        </ResizablePanelGroup>
      ) : (
        <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-4 p-4">
          {makeBlocks()}
          <PreviewStage wide={false} />
          <Recent embedded={props?.embedded} />
        </Scroll>
      )}
    </View>
  );
}

export function Generate() {
  let lastProjectId: string | null = null;
  const openCreate = (category?: string): void => {
    if (category !== undefined) selectCategory(category);
    closeStudio();
    openStudio("create");
  };
  effect(() => {
    const pid = currentProject()?.id ?? null;
    if (pid === null || pid === lastProjectId) return;
    lastProjectId = pid;
    untracked(() => { refreshWorkflows(); refreshProviders(); refreshLibrary(); });
  });
  effect(() => { const pid = currentProject()?.id ?? null; if (pid !== null && library().projectId === pid) syncUiKitProjectAssets(pid, library().assets); });

  const rows = () => {
    const list = CATEGORIES.filter((c) => dockKindFilter() === "all" || (dockKindFilter() === "ui" ? !["motion", "audio", "3d"].includes(c.id) : c.id === dockKindFilter()));
    const out: (typeof CATEGORIES)[number][][] = [];
    for (let i = 0; i < list.length; i += 2) out.push(list.slice(i, i + 2));
    return out;
  };

  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-3 p-4" accessibilityLabel="generate-launcher">
      {currentProject() === null ? <NoContext icon="Wand2" text={t("builder.noProject")} label="generate-no-project" /> : (
        <View class="gap-3">
          <Text class="text-sm font-semibold text-foreground" accessibilityLabel="generate-title">{t("asset.generator")}</Text>
          <View class="gap-3">
            <View class="gap-2" accessibilityLabel="generate-dock-status">
              <View class="flex-row flex-wrap items-center gap-2">
                <Badge text={stateLabel()} tone={stateMark().tone} icon={stateMark().icon} label="generate-dock-state" />
                {saved()?.path ? <Text class="line-clamp-1 min-w-0 flex-1 font-mono text-xs text-muted-foreground">{saved()!.path}</Text> : null}
              </View>
              {failure()?.message ? <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{failure()!.message}</Text> : null}
            </View>
            <ActionToolbar accessibilityLabel="generate-launcher-actions" class="flex-row flex-wrap items-center gap-1.5">
              <ActionButton icon="Wand2" label={t("work.create")} accessibilityLabel="generate-open" primary onPress={() => openCreate("ui")} />
              <ActionButton icon="Sparkles" label={t("asset.promptStudioOpen")} accessibilityLabel="generate-dock-prompt-studio" onPress={() => openPromptStudio({ brief: draft(), ...(selectedWorkflowEntry() !== null ? { workflow: selectedWorkflowEntry()!.label } : {}), style: projectStyle(), onUse: (p) => { draft.set(p); openStudio("create"); } })} />
              <ActionButton icon="LayoutTemplate" label={t("kit.title")} accessibilityLabel="generate-ui-kit" onPress={() => { const id = currentProject()?.id; if (id) openUiKit(id); }} />
            </ActionToolbar>
            <ToggleGroup axis="horizontal" accessibilityLabel="generate-dock-kinds" class="flex-row flex-wrap gap-1">
              {(["all", "ui", "motion", "audio", "3d"] as const).map((k) => (
                <Toggle accessibilityLabel={`generate-dock-kind-${k}`} pressed={dockKindFilter() === k} onChange={() => dockKindFilter.set(k)} class={`h-7 border px-2 ${dockKindFilter() === k ? "border-primary/70 bg-primary/15" : "border-border/70 bg-input/50"} ${round("chip")} ${FOCUS}`}>
                  <Text class={`text-xs ${dockKindFilter() === k ? "font-medium text-primary" : "text-muted-foreground"}`}>{k === "all" ? t("examples.all") : k === "motion" ? t("builder.mediaKind.video") : k === "audio" ? t("builder.mediaKind.audio") : t(`asset.category.${k}`)}</Text>
                </Toggle>
              ))}
            </ToggleGroup>
            {workflows().length > 0 ? <SearchableSelect compact label="generate-dock-workflow" value={selectedWorkflow()} options={workflows().map((w) => ({ value: w.id, label: w.label }))} onChange={selectWorkflow} /> : null}
            <View class="gap-1.5" accessibilityLabel="generate-categories">
              {rows().map((row) => (
                <View class="flex-row gap-2">
                  {row.map((c) => (
                    <Button accessibilityLabel={`generate-category ${c.id}`} onPress={() => openCreate(c.id)} class={`min-w-0 flex-1 flex-row items-center gap-2 border border-border/70 bg-card/60 p-2 hover:bg-accent/50 ${round("card")} ${FOCUS}`}>
                      <GlyphTile name={c.icon} tone={categoryTone(c.id)} small /><Text class="min-w-0 flex-1 line-clamp-1 text-xs font-medium text-foreground">{t(c.key)}</Text><Text class="font-mono text-xs tabular-nums text-muted-foreground">{String(c.types)}</Text>
                    </Button>
                  ))}
                  {row.length === 1 ? <View class="flex-1" /> : null}
                </View>
              ))}
            </View>
            {studioOpen() ? null : <Recent />}
          </View>
        </View>
      )}
    </Scroll>
  );
}
