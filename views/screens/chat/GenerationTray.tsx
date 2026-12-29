import { Image, Text, Video, View } from "nsh";
import { Button, Input, Popover, Progress, Select, Toggle, ToggleGroup } from "nsh/base";
import { uploadMedia } from "../../library";
import { selectedProject, t } from "../../store";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import {
  ActionButton,
  ActionToolbar,
  ActionToolbarGroup,
  ActionToolbarSeparator,
  DISABLED,
  FOCUS,
  IconButton,
  fill,
  fullTip,
  round,
  Tip,
} from "../../ui/kit";
import { SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { ErrorBanner } from "../../ui/surfaces";
import {
  again,
  attachTray,
  canGenerate,
  closeTray,
  comfyReady,
  generateTray,
  imageWorkflows,
  openAssets,
  openTray,
  piperReady,
  projectImages,
  savedVoice,
  trayBusy,
  trayError,
  trayInstruction,
  trayMade,
  trayOpen,
  traySource,
  traySourceAsset,
  trayVoice,
  trayWorkflow,
  workflowNeedsSource,
} from "../../tray";

/**
 * The generation surface of the composer: a floating popover anchored to the sparkles trigger,
 * upgraded with native NSH 0.9.0 Toolbar, ToggleGroup, searchable Select, and Progress.
 */

const QUIET = "text-xs text-muted-foreground";

/** The sparkles button beside Attach; the composer owns the panel it toggles. */
function GenerateButton(props: { disabled: boolean }) {
  return (
    <Button
      accessibilityLabel="generate-tray"
      selected={trayOpen()}
      disabled={props.disabled}
      class={`size-8 items-center justify-center hover:bg-accent selected:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
    >
      <Glyph name="Sparkles" size={15} tone={trayOpen() ? "primary" : "neutral"} />
    </Button>
  );
}

/** A labelled searchable select with recessed input styling. */
function TraySelect(props: {
  label: string;
  value: string;
  items: { value: string; title: string; disabled?: boolean }[];
  onChange(value: string): void;
  disabled?: boolean;
}) {
  const title = (): string =>
    props.items.find((item) => item.value === props.value)?.title ?? props.items[0]?.title ?? "";
  return (
    <View class="gap-1">
      <Text class={QUIET}>{props.label}</Text>
      <Select
        accessibilityLabel={props.label}
        searchable
        searchPlaceholder={t("examples.cloudSearch")}
        value={props.value}
        items={props.items}
        disabled={props.disabled}
        onChange={(event) => {
          if (event.value !== null) props.onChange(event.value);
        }}
        popupClass={selectPopup()}
        itemClass={selectItem()}
        searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`}
        trigger={<SelectTrigger compact value={title()} disabled={props.disabled} />}
      />
    </View>
  );
}

function Instruction(props: { placeholder: string; maxLength: number }) {
  return (
    <Input
      accessibilityLabel="tray-instruction"
      multiline
      maxLength={props.maxLength}
      value={trayInstruction()}
      placeholder={props.placeholder}
      onChange={(event) => trayInstruction.set(event.value)}
      class={`min-h-[52px] max-h-32 border border-border/80 bg-input px-2 py-1 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
    />
  );
}

function Ready(props: { name: string }) {
  return (
    <Text class={`min-w-0 flex-1 truncate ${QUIET}`} accessibilityLabel="tray-ready">
      {fill(t("chatGen.ready"), { name: props.name })}
    </Text>
  );
}

function Hint() {
  return (
    <Text class={`min-w-0 flex-1 ${QUIET}`} accessibilityLabel="tray-hint">
      {t("chatGen.hint")}
    </Text>
  );
}

function Draw(props: { label?: string }) {
  return (
    <ActionButton
      small
      primary
      icon={trayBusy() ? "Loader2" : "Sparkles"}
      label={props.label ?? (trayBusy() ? t("chatGen.drawing") : t("chatGen.generate"))}
      accessibilityLabel={trayBusy() ? "tray-drawing" : "tray-draw"}
      disabled={!canGenerate()}
      onPress={generateTray}
    />
  );
}

function Attach() {
  return (
    <ActionButton
      small
      primary
      icon={trayBusy() ? "Loader2" : "Wand2"}
      label={t("chatGen.attach")}
      accessibilityLabel="tray-attach"
      disabled={trayBusy()}
      onPress={attachTray}
    />
  );
}

function Again() {
  return (
    <ActionButton small icon="RefreshCw" label={t("chatGen.again")} accessibilityLabel="tray-again" onPress={again} />
  );
}

function NotReady() {
  return (
    <View class="gap-2">
      <Text class="text-xs leading-relaxed text-muted-foreground" accessibilityLabel="tray-reason">
        {t("chatGen.needsEngine")}
      </Text>
      <View class="flex-row gap-1.5">
        <ActionButton small icon="Settings2" label={t("chatGen.openAssets")} accessibilityLabel="tray-open-assets" onPress={openAssets} />
      </View>
    </View>
  );
}

function BusyProgress() {
  if (!trayBusy()) return null;
  return (
    <Progress
      indeterminate
      accessibilityLabel="tray-progress"
      trackClass="h-1 w-full overflow-hidden rounded-full bg-muted"
      indicatorClass="h-1 w-1/3 rounded-full bg-primary"
    />
  );
}

function ComfyForm() {
  const workflows = () => {
    const list = imageWorkflows();
    return list.length === 0
      ? [{ value: "", title: t("chatGen.noWorkflow"), disabled: true }]
      : list.map((workflow) => ({ value: workflow.id, title: workflow.name }));
  };
  const images = () => {
    const list = projectImages();
    return [
      { value: "", title: list.length === 0 ? t("media.noSource") : t("media.pickSource"), disabled: list.length === 0 },
      ...list.map((asset) => ({ value: asset.id, title: asset.name })),
    ];
  };
  const made = () => trayMade();
  return (
    <View class="gap-2" accessibilityLabel="tray-comfyui">
      {made() !== null ? (
        <>
          {made()?.url !== "" ? (
            made()?.asset.kind === "video" ? (
              <Video
                accessibilityLabel="tray-video"
                src={made()?.url ?? ""}
                controls
                paused={false}
                repeat
                muted
                class={`w-full bg-muted/30 ${round("card")}`}
                style={{ height: 160 }}
              />
            ) : (
              <Image
                accessibilityLabel="tray-preview"
                src={made()?.url ?? ""}
                class={`w-full bg-muted/30 ${round("card")}`}
                style={{ height: 160, objectFit: "contain" }}
              />
            )
          ) : null}
          <View class="flex-row items-center justify-between gap-2">
            <Ready name={made()?.asset.name ?? ""} />
            <ActionToolbar accessibilityLabel="tray-result-actions" class="flex-row items-center gap-1.5">
              <ActionToolbarGroup class="flex-row items-center gap-1.5">
                <Again />
                <Attach />
              </ActionToolbarGroup>
            </ActionToolbar>
          </View>
        </>
      ) : (
        <>
          <TraySelect label={t("chatGen.workflow")} value={trayWorkflow()} items={workflows()} onChange={(value) => trayWorkflow.set(value)} />
          {workflowNeedsSource() ? (
            <View class="flex-row items-end gap-1.5">
              <View class="min-w-0 flex-1">
                <TraySelect
                  label={t("media.source")}
                  value={traySourceAsset()}
                  items={images()}
                  onChange={(value) => traySourceAsset.set(value)}
                />
              </View>
              <IconButton
                icon="Upload"
                label="tray-upload-source"
                hint={t("builder.mediaAdd")}
                disabled={trayBusy() || selectedProject() === null}
                onPress={() => {
                  const pid = selectedProject()?.id;
                  if (pid) uploadMedia(pid, true, (asset) => traySourceAsset.set(asset.id));
                }}
              />
            </View>
          ) : null}
          <Instruction placeholder={t("chatGen.imagePrompt")} maxLength={1200} />
          <BusyProgress />
          <View class="flex-row items-center justify-between gap-2">
            <Hint />
            <ActionToolbar accessibilityLabel="tray-actions" class="flex-row items-center gap-1.5">
              <ActionToolbarGroup class="flex-row items-center gap-1.5">
                <Draw />
              </ActionToolbarGroup>
            </ActionToolbar>
          </View>
        </>
      )}
      {trayError() === "" ? null : <ErrorBanner label="tray-error" compact text={trayError()} />}
    </View>
  );
}

function SpeechForm() {
  return (
    <View class="gap-2" accessibilityLabel="tray-piper">
      <View class="gap-1">
        <Text class={QUIET}>{t("chatGen.voice")}</Text>
        <Input
          accessibilityLabel="tray-voice"
          maxLength={60}
          value={trayVoice()}
          placeholder={savedVoice() !== "" ? savedVoice() : t("chatGen.voiceDefault")}
          onChange={(event) => trayVoice.set(event.value)}
          class={`h-8 border border-border/80 bg-input px-2 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
        />
      </View>
      <Instruction placeholder={t("chatGen.speechPrompt")} maxLength={1200} />
      <BusyProgress />
      <View class="flex-row items-center justify-between gap-2">
        <Hint />
        <ActionToolbar accessibilityLabel="tray-speech-actions" class="flex-row items-center gap-1.5">
          <ActionToolbarGroup class="flex-row items-center gap-1.5">
            <Draw />
          </ActionToolbarGroup>
        </ActionToolbar>
      </View>
      {trayError() === "" ? null : <ErrorBanner label="tray-error" compact text={trayError()} />}
    </View>
  );
}

function Sources() {
  const selectSource = (source: "comfyui" | "piper") => {
    traySource.set(source);
    trayMade.set(null);
    trayError.set("");
  };
  const toggleChip = (source: "comfyui" | "piper", label: string, ready: boolean) => (
    <Toggle
      accessibilityLabel={`tray-source ${source}`}
      disabled={!ready}
      pressed={traySource() === source && ready}
      onChange={() => selectSource(source)}
      class={
        traySource() === source && ready
          ? `h-7 items-center justify-center border border-primary/45 bg-primary/10 px-2 hover:bg-primary/15 ${round("chip")} ${FOCUS} ${DISABLED}`
          : `h-7 items-center justify-center border border-border px-2 hover:bg-accent ${round("chip")} ${FOCUS} ${DISABLED}`
      }
    >
      <Text class={traySource() === source && ready ? "text-xs font-medium text-primary" : "text-xs text-muted-foreground"}>{label}</Text>
    </Toggle>
  );
  return (
    <ActionToolbar accessibilityLabel="tray-sources" class="w-full flex-row flex-wrap items-center gap-1">
      <ToggleGroup axis="horizontal" class="flex-row items-center gap-1">
        {toggleChip("comfyui", "ComfyUI", comfyReady())}
        {piperReady() ? (
          toggleChip("piper", "Piper", true)
        ) : (
          <Tip tip={fullTip(t("chatGen.needsEngine"))}>{toggleChip("piper", "Piper", false)}</Tip>
        )}
      </ToggleGroup>
      <ActionToolbarSeparator class="ms-auto mx-1 h-4 w-px shrink-0 bg-border/80" />
      <Tip tip={fullTip(t("chatGen.sources"))} class="shrink-0">
        <Button
          accessibilityLabel="tray-open-sources"
          onPress={openAssets}
          class={`h-7 flex-row items-center gap-1 border border-border px-2 hover:bg-accent ${round("chip")} ${FOCUS} ${DISABLED}`}
        >
          <Glyph name="Settings2" size={GLYPH_SIZE.mark} tone="neutral" />
          <Text class="text-xs text-muted-foreground">{t("chatGen.sources")}</Text>
        </Button>
      </Tip>
    </ActionToolbar>
  );
}

function Body() {
  if (traySource() === "piper") {
    return <View class="gap-2" accessibilityLabel="tray-body">{piperReady() ? <SpeechForm /> : <NotReady />}</View>;
  }
  return (
    <View class="gap-2" accessibilityLabel="tray-body">
      {comfyReady() ? <ComfyForm /> : <NotReady />}
    </View>
  );
}

/** The tray itself: the sparkles trigger and the panel the composer anchors over its box. */
export function GenerationTray(props: { disabled: boolean }) {
  return (
    <Tip tip={fullTip(t("chatGen.open"))}>
      <Popover
        open={!props.disabled && trayOpen()}
        onOpenChange={(event) => {
          if (event.open && !props.disabled) openTray();
          else closeTray();
        }}
        placement="top"
        align="start"
        offset={8}
        popupClass={`w-[30rem] max-w-full gap-2 border border-border bg-popover p-3 shadow-lg ${round("surface")}`}
        trigger={<GenerateButton disabled={props.disabled} />}
      >
        <View class="gap-2" accessibilityLabel="generation-tray">
          <View class="flex-row items-center gap-2">
            <View class={`size-6 shrink-0 items-center justify-center border border-border/60 bg-background/60 ${round("control")}`}>
              <Glyph name="Sparkles" size={GLYPH_SIZE.badge} tone="primary" />
            </View>
            <Text class="min-w-0 flex-1 text-xs font-semibold text-foreground">{t("chatGen.title")}</Text>
            <IconButton icon="X" label={t("common.close")} hint={t("common.close")} onPress={closeTray} size={GLYPH_SIZE.badge} />
          </View>
          <Sources />
          <Body />
        </View>
      </Popover>
    </Tip>
  );
}
