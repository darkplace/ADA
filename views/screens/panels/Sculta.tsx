import { Image, Scroll, Text, View, effect, signal, untracked } from "nsh";
import { Input, Progress, Select, Toggle, ToggleGroup } from "nsh/base";
import { fmtBytes } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { library, openViewerAsset, requestMediaBytes, thumbOf } from "../../library";
import {
  SCULTA_FORMATS,
  SCULTA_VIEWS,
  SCULTA_MAX_CODE_CHARS,
  SCULTA_MAX_SIZE,
  SCULTA_MIN_SIZE,
  type ScultaView,
  canCancelSculta,
  canStartSculta,
  cancelSculta,
  connectSculta,
  refreshScultaStatus,
  scultaBusy,
  scultaCode,
  scultaFailure,
  scultaFormats,
  scultaJobId,
  scultaPhase,
  scultaResults,
  scultaSize,
  scultaStage,
  scultaStatus,
  scultaStatusChecking,
  scultaView,
  setScultaSize,
  setScultaView,
  startSculta,
  toggleScultaFormat,
} from "../../sculta";
import {
  animated,
  go,
  openProjectCreate,
  selectedProject as currentProject,
  selectProject,
  snapshot,
  t,
} from "../../store";
import { BAR_INDICATOR, BAR_TRACK } from "../../ui/data";
import { NumberStepField, SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, InfoHint, IconButton, Section, Tip, fill, fullTip, round } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, type BadgeToneName } from "../../ui/surfaces";

/** The Sculta-Pipe example the editor offers as placeholder and inserts on demand. */
const SCULTA_EXAMPLE_CODE = "flange = box(4,2,0.4) | cut(cyl(0.5,1))";

function StatusPanel() {
  const mark = (): { text: string; tone: BadgeToneName; icon: IconName } => {
    const status = scultaStatus();
    if (status === null) return { text: t("settings.checking"), tone: "neutral", icon: "Loader2" };
    if (status.available) return { text: t("update.status.available"), tone: "ok", icon: "Check" };
    return { text: t("builder.settings.unavailable"), tone: "warn", icon: "CircleSlash" };
  };
  const detail = (): string => {
    const status = scultaStatus();
    if (status === null) return "";
    const parts: string[] = [];
    if (status.message !== undefined && status.message !== "") {
      parts.push(status.message);
    } else {
      const expected = status.expectedVersion !== "" ? status.expectedVersion : "0.4.7";
      parts.push(fill(t("builder.settings.expected"), { version: expected }));
    }
    if (status.isolation !== "") parts.push(fill(t("sculta.isolation"), { mode: status.isolation }));
    return parts.join(" · ");
  };
  return (
    <View class="gap-1.5" accessibilityLabel="sculta-status">
      <View class="flex-row flex-wrap items-center gap-1.5">
        <View class="shrink-0 flex-row items-center">
          <Badge label="sculta-availability" text={mark().text} tone={mark().tone} icon={mark().icon} />
        </View>
        {scultaStatus()?.version ? <Text class="font-mono text-xs text-muted-foreground">{`v${scultaStatus()?.version ?? ""}`}</Text> : null}
        <InfoHint label={t("builder.status")} text={detail()} />
        <View class="min-w-0 flex-1" />
        <IconButton
          icon="RefreshCw"
          label="sculta-refresh"
          hint={t("common.refresh")}
          size={GLYPH_SIZE.action}
          disabled={scultaStatusChecking()}
          onPress={refreshScultaStatus}
        />
      </View>
      {scultaStatus()?.binaryPath ? (
        <Tip tip={fullTip(scultaStatus()?.binaryPath ?? "")} class="min-w-0">
          <Text class="line-clamp-1 min-w-0 font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-binary">{scultaStatus()?.binaryPath ?? ""}</Text>
        </Tip>
      ) : null}
      {scultaStatus()?.message ? (
        <Text
          class={scultaStatus()?.available === false ? "text-xs text-warning" : "text-xs text-muted-foreground"}
          accessibilityLabel="sculta-status-message"
        >
          {scultaStatus()?.message ?? ""}
        </Text>
      ) : null}
      {scultaStatus()?.code ? (
        <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-status-code">{scultaStatus()?.code ?? ""}</Text>
      ) : null}
    </View>
  );
}

function ProjectPicker() {
  const projects = () => snapshot().projects;
  return (
    <View accessibilityLabel="sculta-no-project" class={`gap-2.5 border border-warning/40 bg-warning/10 p-3 ${round("card")}`}>
      <View class="flex-row items-center gap-2">
        <Glyph name="FolderKanban" size={GLYPH_SIZE.action} tone="warning" />
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="min-w-0 text-xs font-medium text-foreground">{t("builder.noProject")}</Text>
          <Text class="min-w-0 text-xs text-muted-foreground">{t("sculta.need.project")}</Text>
        </View>
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        {projects().length > 0 ? (
          <View class="min-w-0 flex-1">
            <Select
              accessibilityLabel="sculta-project-select"
              searchable
              searchPlaceholder={t("examples.cloudSearch")}
              value={null}
              placeholder={t("nav.projects")}
              items={projects().map((project) => ({ value: project.id, title: project.name }))}
              onChange={(event) => { if (event.value !== null) selectProject(event.value); }}
              popupClass={selectPopup()}
              itemClass={selectItem()}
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
          accessibilityLabel="sculta-new-project"
          onPress={() => { go("projects"); openProjectCreate(); }}
        />
      </View>
    </View>
  );
}

function CodeEditor() {
  return (
    <View class="gap-1.5">
      <View class="flex-row flex-wrap items-center gap-1.5">
        <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
          <Glyph name="Code" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("settings.chat.tab.code")}</Text>
          <InfoHint label={t("settings.chat.tab.code")} text={t("sculta.help")} />
        </View>
        <ActionButton
          small
          icon="Sparkles"
          label={t("sculta.example")}
          accessibilityLabel="sculta-insert-example"
          disabled={scultaBusy()}
          onPress={() => { if (!scultaBusy()) scultaCode.set(SCULTA_EXAMPLE_CODE); }}
        />
      </View>
      <Input
        accessibilityLabel="sculta-code"
        multiline
        maxLength={SCULTA_MAX_CODE_CHARS}
        value={scultaCode()}
        disabled={scultaBusy()}
        placeholder={SCULTA_EXAMPLE_CODE}
        onChange={(event) => scultaCode.set(event.value)}
        class={`min-h-[140px] max-h-80 border border-border/80 bg-input p-2.5 font-mono text-xs text-foreground hover:border-ring/70 ${FOCUS} ${DISABLED} ${round("control")}`}
      />
    </View>
  );
}

function Formats() {
  return (
    <View class="gap-1">
      <View class="flex-row items-center gap-1">
        <Text class="text-xs text-muted-foreground">{t("task.export")}</Text>
        <InfoHint label={t("task.export")} text={t("sculta.formatsHint")} />
      </View>
      <ToggleGroup
        axis="horizontal"
        disabled={scultaBusy()}
        accessibilityLabel="sculta-formats"
        class={`inline-flex flex-row flex-wrap items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}
      >
        {SCULTA_FORMATS.map((format) => {
          const active = (): boolean => scultaFormats().includes(format);
          return (
            <Toggle
              accessibilityLabel={`sculta-format-${format}`}
              pressed={active()}
              disabled={scultaBusy()}
              onChange={() => toggleScultaFormat(format)}
              class={`h-8 min-h-0 shrink-0 inline-flex flex-row items-center justify-center whitespace-nowrap px-2.5 text-xs font-medium ${round("chip")} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${
                active()
                  ? "bg-primary/15 text-primary hover:bg-primary/20"
                  : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
              }`}
            >
              <Text class={`whitespace-nowrap text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>{format.toUpperCase()}</Text>
            </Toggle>
          );
        })}
      </ToggleGroup>
    </View>
  );
}

function Results() {
  const previewFailed = signal<string | null>(null);
  const projectId = (): string => currentProject()?.id ?? "";
  const pngResult = () => scultaResults().find((asset) => asset.mime === "image/png" || /\.png$/i.test(asset.name)) ?? null;
  const libraryAsset = (id: string) => {
    const pid = projectId();
    return pid !== "" && library().projectId === pid ? library().assets.find((asset) => asset.id === id) ?? null : null;
  };
  const previewAsset = () => {
    const png = pngResult();
    return png === null ? null : libraryAsset(png.id);
  };
  const previewSrc = () => {
    const asset = previewAsset();
    return asset === null ? "" : thumbOf(asset);
  };
  effect(() => {
    const png = pngResult();
    const asset = png === null ? null : libraryAsset(png.id);
    if (asset === null) return;
    if (thumbOf(asset) === "") untracked(() => requestMediaBytes(projectId() || null, asset.id, asset.size, true));
  });
  const kindLabel = (kind: string): string => {
    if (kind === "image") return t("builder.mediaImage");
    if (kind === "model") return t("builder.mediaKind.model");
    if (kind === "video") return t("builder.mediaKind.video");
    if (kind === "audio") return t("builder.mediaKind.audio");
    return kind;
  };
  return (
    <View class="gap-2" accessibilityLabel="sculta-result">
      <Section icon="Box" text={t("asset.result")} />
      {pngResult() === null ? null : (
        <View class="gap-1" accessibilityLabel="sculta-preview-section">
          <Text class="text-xs text-muted-foreground">{t("settings.preview")}</Text>
          {previewFailed() !== null ? (
            <ErrorBanner compact label="sculta-preview-error" text={previewFailed() ?? ""} />
          ) : previewSrc() !== "" ? (
            <Image
              accessibilityLabel="sculta-preview"
              src={previewSrc()}
              class={`h-44 w-full bg-muted/30 ${round("control")}`}
              style={{ objectFit: "contain" }}
              onError={(event) => previewFailed.set(event.message)}
            />
          ) : (
            <View class={`h-32 w-full items-center justify-center gap-1.5 bg-muted/30 ${round("control")}`} accessibilityLabel="sculta-preview-loading">
              <Glyph name="Image" size={GLYPH_SIZE.empty} color="muted-foreground" />
              <Text class="text-xs text-muted-foreground">{t("tui.loading")}</Text>
            </View>
          )}
        </View>
      )}
      <View class="gap-1">
        {scultaResults().map((asset) => (
          <View class={`flex-row flex-wrap items-center gap-2 border border-border/60 bg-background/40 px-2 py-1.5 ${round("card")}`} accessibilityLabel={`sculta-asset ${asset.id}`}>
            <Tip tip={fullTip(asset.name)} class="min-w-0 flex-1">
              <View class="min-w-0 gap-0.5">
                <Text class="line-clamp-1 min-w-0 text-xs font-medium text-foreground">{asset.name}</Text>
                <Text class="font-mono text-xs text-muted-foreground">{`${kindLabel(asset.kind)} · ${fmtBytes(asset.bytes)}`}</Text>
              </View>
            </Tip>
            <ActionButton
              small
              icon="Eye"
              label={t("viewer.open")}
              accessibilityLabel={`sculta-open-viewer ${asset.id}`}
              onPress={() => openViewerAsset(asset.id)}
            />
          </View>
        ))}
      </View>
    </View>
  );
}

function stageText(stage: string): string {
  if (stage === "evaluating") return t("sculta.stage.evaluating");
  if (stage === "exporting") return t("sculta.stage.exporting");
  if (stage === "importing") return t("sculta.stage.importing");
  return stage;
}

function JobState() {
  const mark = (): { text: string; tone: BadgeToneName; icon: IconName } => {
    switch (scultaPhase()) {
      case "queued":
        return { text: fill("builder.queued", { count: 1 }), tone: "info", icon: "Clock" };
      case "progress":
        return { text: t("trace.running"), tone: "info", icon: "Loader2" };
      case "done":
        return { text: t("state.done"), tone: "ok", icon: "Check" };
      case "error":
        return { text: t("tui.section.error"), tone: "bad", icon: "TriangleAlert" };
      case "cancelled":
        return { text: t("state.cancelled"), tone: "neutral", icon: "CircleSlash" };
      default:
        return { text: t("common.ready"), tone: "neutral", icon: "Circle" };
    }
  };
  return (
    <View>
      {scultaPhase() === "idle" ? (
        scultaBusy() ? null : (
          <EmptyState icon="Boxes" text={t("sculta.empty")} label="sculta-empty" />
        )
      ) : (
        <View class="gap-1.5" accessibilityLabel="sculta-job">
          <View class="flex-row flex-wrap items-center gap-1.5">
            <View class="shrink-0 flex-row items-center">
              <Badge label="sculta-job-state" text={mark().text} tone={mark().tone} icon={mark().icon} />
            </View>
            {scultaPhase() === "progress" && scultaStage() !== null ? (
              <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-job-stage">{stageText(scultaStage() ?? "")}</Text>
            ) : null}
            {scultaJobId() !== null ? (
              <Text class="line-clamp-1 min-w-0 flex-1 font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-job-id">{scultaJobId() ?? ""}</Text>
            ) : null}
          </View>
          {scultaBusy() ? (
            <Progress
              indeterminate
              accessibilityLabel={t("task.progress")}
              trackClass={BAR_TRACK}
              indicatorClass={`${BAR_INDICATOR} w-1/3`}
            />
          ) : null}
          {scultaPhase() === "error" && scultaFailure() !== null ? (
            <View class="gap-1">
              <ErrorBanner compact label="sculta-error" text={scultaFailure()?.message || t("work.error")} />
              {scultaFailure()?.code ? (
                <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel="sculta-error-code">{scultaFailure()?.code ?? ""}</Text>
              ) : null}
            </View>
          ) : null}
          {scultaPhase() === "cancelled" ? (
            <Text class="text-xs text-muted-foreground" accessibilityLabel="sculta-cancelled">{t("event.cancelled")}</Text>
          ) : null}
          {scultaPhase() === "done" ? <Results /> : null}
        </View>
      )}
    </View>
  );
}

export function Sculta() {
  effect(() => {
    untracked(() => {
      connectSculta();
      refreshScultaStatus();
    });
  });
  const projectId = (): string | null => currentProject()?.id ?? null;
  const canStart = (): boolean => canStartSculta(projectId());
  const startHint = (): string | undefined => {
    if (canStart()) return undefined;
    const status = scultaStatus();
    if (status === null) return scultaStatusChecking() ? t("sculta.need.checking") : t("sculta.need.available");
    if (!status.available) return status.message !== undefined && status.message !== "" ? status.message : t("sculta.need.available");
    if (scultaBusy()) return t("sculta.need.busy");
    if (projectId() === null) return t("sculta.need.project");
    if (scultaCode().trim() === "") return t("sculta.need.code");
    if (scultaFormats().length === 0) return t("sculta.need.formats");
    const size = scultaSize();
    if (!Number.isInteger(size) || size < SCULTA_MIN_SIZE || size > SCULTA_MAX_SIZE) {
      return fill(t("sculta.need.size"), { min: SCULTA_MIN_SIZE, max: SCULTA_MAX_SIZE });
    }
    return undefined;
  };
  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-3 p-3" accessibilityLabel="panel-body-sculta">
      <StatusPanel />
      {currentProject() === null ? (
        <ProjectPicker />
      ) : (
        <View class="gap-3">
          <CodeEditor />
          <View class="flex-row flex-wrap gap-2">
            <View class="min-w-0 flex-1 gap-1">
              <View class="flex-row items-center gap-1">
                <Text class="text-xs text-muted-foreground">{t("viewer.preset")}</Text>
                <InfoHint label={t("viewer.preset")} text={t("sculta.viewHint")} />
              </View>
              <Select
                accessibilityLabel="sculta-view"
                items={SCULTA_VIEWS.map((view) => ({ value: view, title: view }))}
                value={scultaView()}
                disabled={scultaBusy()}
                onChange={(event) => {
                  const value = event.value;
                  if (value !== null && (SCULTA_VIEWS as readonly string[]).includes(value)) setScultaView(value as ScultaView);
                }}
                popupClass={selectPopup()}
                itemClass={selectItem()}
                trigger={<SelectTrigger value={scultaView()} disabled={scultaBusy()} />}
              />
            </View>
            <View class="min-w-0 flex-1">
              <NumberStepField
                label={t("integrations.local.size")}
                hint={t("sculta.sizeHint")}
                accessibilityLabel={t("integrations.local.size")}
                value={scultaSize()}
                min={SCULTA_MIN_SIZE}
                max={SCULTA_MAX_SIZE}
                step={1}
                widthClass="w-full"
                disabled={scultaBusy()}
                onChange={setScultaSize}
              />
            </View>
          </View>
          <Formats />
          <ActionToolbar accessibilityLabel="sculta-actions" class="flex-row flex-wrap items-center gap-2">
            <ActionToolbarGroup class="flex-row flex-wrap items-center gap-2">
              <ActionButton
                icon="Play"
                label={t("common.start")}
                accessibilityLabel="sculta-start"
                primary
                disabled={!canStart()}
                hint={startHint()}
                onPress={() => {
                  const pid = projectId();
                  if (pid !== null) startSculta(pid);
                }}
              />
              <ActionButton
                icon="CircleStop"
                label={t("common.cancel")}
                accessibilityLabel="sculta-cancel"
                disabled={!canCancelSculta()}
                hint={t("common.cancel")}
                onPress={cancelSculta}
              />
            </ActionToolbarGroup>
          </ActionToolbar>
          <JobState />
        </View>
      )}
    </Scroll>
  );
}
