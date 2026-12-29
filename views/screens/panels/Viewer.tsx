import { Image, Scroll, Text, Video, View, computed, effect, keymap, signal, untracked, type JSX } from "nsh";
import { Button, Carousel, CarouselContent, CarouselItem, CarouselNext, CarouselPrevious, ContextMenu, DataTable, HoverCard, Menu, MenuItem, MenuSeparator, ResizablePanel, ResizablePanelGroup, Tab, Tabs, Toggle, ToggleGroup, type DataTableCell, type DataTableHeaderCell, type DataTableSort } from "nsh/base";
import { fmtBytes, fmtInt } from "../../format";
import { failureFor, openPath } from "../../fsopen";
import { openStudioCreate } from "../../generate";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { type LibraryAsset, assetUrlFor, fullOf, library, mediaOpBusy, mediaOpError, mediaReadOf, mediaUrlErrorFor, posterOf, refreshLibrary, removeMedia, requestMediaBytes, requestMediaUrl, requestVideoFrame, requestedViewerAsset, thumbOf, uploadMedia, videoPosters } from "../../library";
import { ModelViewer, type ModelStats } from "../../ModelViewer";
import { onPanelLeave, panelState } from "../../panels";
import { type RecipeView, forgetRecipe, recipeView, requestRecipe, saveSlice, setSliceInset } from "../../recipe";
import { type SlicePreview, drawable, forgetSlicePreview, prepareSlicePreview, slicePreview } from "../../slice-preview";
import { openStudio, screen, selectedProject, studioSection, t, viewerUiKitMode } from "../../store";
import { uiKitProjectId } from "../../ui-kit";
import { DataTable as SimpleTable } from "../../ui/data";
import { NumberStepField, SearchField, SegmentedChoice, SliderField } from "../../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, HintBox, IconButton, Tip, fullTip, round, scopedTrack } from "../../ui/kit";
import { showAlertDialog } from "../../ui/overlays";
import { Badge, EmptyState, ErrorBanner } from "../../ui/surfaces";
import { UiKitTab } from "../UiKitPreview";

const KIND_FILTERS = ["all", "image", "video", "audio", "model", "font", "archive", "other"] as const;
const SLICE_EDGES = [["left", "L"], ["top", "T"], ["right", "R"], ["bottom", "B"]] as const;
type ViewMode = "cards" | "table";
type InspectorTab = "preview" | "slice" | "metadata";

const kind = signal("all");
const query = signal("");
const viewMode = signal<ViewMode>("cards");
const sort = signal<DataTableSort | null>(null);
const inspectorTab = signal<InspectorTab>("preview");
const picked = signal<string | null>(null);
const failed = signal<Record<string, string>>({});
const checkerboard = signal(false);
const dimensions = signal<Record<string, { width: number; height: number }>>({});
const modelStats = signal<ModelStats | null>(null);
const browserSplit = signal<number>(210);

onPanelLeave("viewer", () => {
  kind.set("all"); query.set(""); viewMode.set("cards"); sort.set(null); inspectorTab.set("preview");
  picked.set(null); failed.set({}); checkerboard.set(false); modelStats.set(null); viewerUiKitMode.set(false); forgetRecipe(); forgetSlicePreview();
});

const MENU_POPUP = `z-50 min-w-44 border border-border bg-popover p-1 text-popover-foreground shadow-md ${round("card")}`;
const MENU_ITEM = `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-foreground hover:bg-accent focus:bg-accent ${round("control")} ${DISABLED}`;
const MENU_ITEM_DESTRUCTIVE = `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-destructive hover:bg-destructive/10 focus:bg-destructive/10 ${round("control")} ${DISABLED}`;

const assets = computed(() => (selectedProject() !== null && library().projectId === selectedProject()?.id ? library().assets : []));
const group = (asset: LibraryAsset) => (["image", "video", "audio", "model", "font", "archive"].includes(asset.kind) ? asset.kind : "other");
const availableKinds = computed(() => {
  const present = new Set(assets().map(group));
  return KIND_FILTERS.filter((v) => v !== "all" && present.has(v));
});
const visible = computed(() => {
  const q = query().trim().toLowerCase();
  return assets().filter((a) => (kind() === "all" || group(a) === kind()) && (q === "" || `${a.name} ${a.kind} ${kindLabel(a.kind)}`.toLowerCase().includes(q)));
});
const sortedVisible = computed(() => {
  const rows = visible();
  const by = sort();
  if (!by) return rows;
  const sign = by.direction === "descending" ? -1 : 1;
  return [...rows].sort((a, b) => (by.key === "size" ? sign * (a.size - b.size) : by.key === "kind" ? sign * kindLabel(a.kind).localeCompare(kindLabel(b.kind)) : sign * a.name.localeCompare(b.name)));
});

const inStudioMedia = () => (screen() === "studio" || screen() === "explore") && studioSection() === "media";
const viewerActive = () => panelState().active === "viewer" || inStudioMedia();
const stageFor = (requireSelection: boolean): LibraryAsset | null => {
  const list = visible();
  return list.find((a) => a.id === picked()) ?? (requireSelection ? null : list[0] ?? null);
};
const stage = computed(() => stageFor(inStudioMedia()));
const hasRecipe = computed(() => recipeView()?.recipe != null);
const showSliceTools = computed(() => recipeView() !== null && stage()?.kind === "image");

function askSlicePreview(auto: boolean): void {
  const asset = stage();
  if (asset && asset.kind === "image") prepareSlicePreview(selectedProject()?.id ?? null, asset.id, asset.size, auto);
}
const dataUriFromSource = (s: string | null | undefined) => (s && s.startsWith("url(") && s.endsWith(")") ? s.slice(4, -1) : s ?? "");
const kindIcon = (v: string): IconName => (v === "image" ? "Images" : v === "video" ? "FileVideo" : v === "audio" ? "FileAudio" : v === "model" ? "Box" : "File");
function kindLabel(v: string): string {
  const m: Record<string, string> = { image: "builder.mediaImage", video: "builder.mediaKind.video", audio: "builder.mediaKind.audio", model: "builder.mediaKind.model", font: "builder.mediaKind.font", archive: "builder.mediaKind.archive" };
  return t(m[v] ?? "builder.mediaKind.other");
}
const filterLabel = (v: string) => (v === "model" || v === "font" || v === "archive" ? t(`builder.mediaKind.${v}`) : t(`viewerFilter_${v}`));

function step(delta: number): void {
  const list = visible();
  if (list.length < 2) return;
  const at = list.findIndex((a) => a.id === stage()?.id);
  const next = list[(at + delta + list.length) % list.length];
  if (next) picked.set(next.id);
}
function shortDate(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}
function assetDims(asset: LibraryAsset | null): string | null {
  if (!asset) return null;
  const m = dimensions()[asset.id];
  const w = m?.width ?? asset.width;
  const h = m?.height ?? asset.height;
  return w && h ? `${w}×${h}` : null;
}
function assetMetaLine(asset: LibraryAsset | null): string {
  if (!asset) return "";
  return [fmtBytes(asset.size), assetDims(asset), shortDate(asset.mtime)].filter(Boolean).join(" · ");
}
function openProjectUiKit(projectId: string): void {
  if (!projectId) return;
  uiKitProjectId.set(projectId);
  viewerUiKitMode.set(true);
  refreshLibrary();
  if (panelState().active !== "viewer" && (screen() !== "studio" && screen() !== "explore" || studioSection() !== "media")) {
    openStudio("media");
  }
}
async function confirmRemoveMedia(projectId: string, asset: LibraryAsset): Promise<void> {
  if (mediaOpBusy()) return;
  if (await showAlertDialog({ title: t("common.delete"), description: `${asset.name} (${fmtBytes(asset.size)})`, confirmLabel: t("common.delete"), cancelLabel: t("common.cancel"), destructive: true })) {
    removeMedia(projectId, asset.id);
  }
}

function AssetMenuItems(props: { asset: LibraryAsset }) {
  const pid = () => selectedProject()?.id ?? "";
  return (
    <>
      <MenuItem accessibilityLabel="viewer-menu-uikit" disabled={!pid()} onSelect={() => openProjectUiKit(pid())} class={MENU_ITEM}><Glyph name="LayoutTemplate" size={13} tone="primary" /><Text class="text-xs text-foreground">{t("kit.title")}</Text></MenuItem>
      <MenuItem accessibilityLabel="viewer-menu-open" disabled={!props.asset.path} onSelect={() => openPath("viewer", props.asset.path)} class={MENU_ITEM}><Glyph name="ExternalLink" size={13} tone="neutral" /><Text class="text-xs text-foreground">{t("builder.pinOpen")}</Text></MenuItem>
      <MenuSeparator class="my-1 h-px bg-border" />
      <MenuItem destructive accessibilityLabel="viewer-menu-delete" disabled={!pid() || mediaOpBusy()} onSelect={() => { if (pid()) void confirmRemoveMedia(pid(), props.asset); }} class={MENU_ITEM_DESTRUCTIVE}><Glyph name="Trash2" size={13} tone="destructive" /><Text class="text-xs text-destructive">{t("common.delete")}</Text></MenuItem>
    </>
  );
}

function FilmTile(props: { asset: LibraryAsset; active: boolean }) {
  const asset = () => props.asset;
  const picture = () => (failed()[asset().path] === undefined ? (asset().kind === "image" ? thumbOf(asset()) : posterOf(asset())) || null : null);
  return (
    <View accessibilityLabel={`media-tile-${asset().id}`} class="shrink-0">
      <ContextMenu
        popupClass={MENU_POPUP}
        trigger={
          <Button accessibilityLabel={`asset ${asset().name}`} onPress={() => picked.set(asset().id)} class={`overflow-hidden border bg-muted/30 hover:bg-accent ${props.active ? "border-2 border-primary" : "border-border/60"} ${FOCUS} ${DISABLED} ${round("control")}`} style={{ width: 76, height: 76, position: "relative" }}>
            {picture() ? (
              <Image accessibilityLabel={`${asset().kind === "image" ? "image" : "poster"} ${asset().id}`} src={picture() ?? ""} class="h-full w-full" style={{ objectFit: "cover" }} onError={(e) => failed.set({ ...failed(), [asset().path]: e.message })} />
            ) : (
              <View accessibilityLabel={`tile ${asset().id}`} class="h-full w-full items-center justify-center"><Glyph name={kindIcon(asset().kind)} size={22} color="muted-foreground" /></View>
            )}
            <View class="bg-background/85 px-1 py-0.5" style={{ position: "absolute", left: 0, right: 0, bottom: 0 }}><Text class="line-clamp-1 text-xs text-foreground">{asset().name}</Text></View>
          </Button>
        }
      >
        <AssetMenuItems asset={asset()} />
      </ContextMenu>
    </View>
  );
}

function AssetTable(props: { rows: LibraryAsset[]; selectedId: string | null }) {
  const track = scopedTrack();
  const rows = () => props.rows;
  const activeRow = () => { const idx = rows().findIndex((i) => i.id === props.selectedId); return idx >= 0 ? idx : null; };
  return (
    <DataTable
      accessibilityLabel="viewer-table" class="min-h-0 w-full flex-1"
      columns={[{ key: "name", title: t("np.name"), grow: 2, width: 90, minWidth: 90, sortable: true }, { key: "kind", title: t("examples.section"), width: 112, sortable: true }, { key: "size", title: t("integrations.local.size"), width: 90, align: "end", sortable: true }]}
      data={rows().map((a) => ({ name: a.name, kind: kindLabel(a.kind), size: fmtBytes(a.size) }))}
      sort={sort()} onSortChange={(e) => sort.set(e.sort)} selection={{ row: activeRow() }}
      onSelectionChange={(e) => { const idx = e.selection?.row; if (typeof idx === "number" && rows()[idx]) picked.set(rows()[idx]!.id); }}
      onRowPress={(e) => { if (rows()[e.row]) picked.set(rows()[e.row]!.id); }}
      rowHeight={34} headerHeight={28} rowHeader={false} columnSelectable={false} resizableColumns={false} movableColumns={false} stripe horizontalScrollbar
      classes={{ root: `overflow-hidden border border-border/60 bg-background/40 ${round("card")}`, header: "border-b border-border/60 bg-muted/30", headerCell: "px-1", row: "border-b border-border/50 hover:bg-accent/40", rowOdd: "bg-muted/15", rowSelected: "bg-primary/15", cell: "px-1 justify-center" }}
      renderHeaderCell={(cell: DataTableHeaderCell) => (
        <View ref={track(`viewer:header:${cell.key}`)} class={`w-full flex-row items-center gap-1 ${cell.key === "size" ? "justify-end" : "justify-start"}`}>
          <Text ref={track(`viewer:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
          {cell.sort ? <Glyph name={cell.sort === "ascending" ? "ChevronUp" : "ChevronDown"} size={GLYPH_SIZE.badge} tone="primary" /> : null}
        </View>
      )}
      renderCell={(cell: DataTableCell) => {
        const asset = rows()[cell.row];
        if (!asset) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
        if (cell.key === "kind") {
          return (
            <View ref={track(`viewer:${cell.row}:kind`)} class="w-full min-w-0 flex-row items-center justify-center">
              <Badge text={cell.text} measure={track(`viewer:${cell.row}:kind-badge`)} />
            </View>
          );
        }
        if (cell.key === "size") return <Text class="w-full text-end font-mono text-xs tabular-nums text-muted-foreground">{cell.text}</Text>;
        return (
          <HoverCard openDelay={450} closeDelay={180} placement="bottom" align="start" popupClass={`w-60 border border-border bg-popover p-2.5 shadow-md ${round("card")}`} trigger={
            <ContextMenu popupClass={MENU_POPUP} trigger={<View focusable tooltip={<HintBox text={`${asset.name} · ${assetMetaLine(asset)}`} wide />} accessibilityLabel={asset.name} class={`w-full flex-row items-center gap-1.5 ${FOCUS} ${round("control")}`}><Glyph name={kindIcon(asset.kind)} size={13} tone="neutral" /><Text class="line-clamp-1 min-w-0 flex-1 text-xs font-medium text-foreground">{cell.text}</Text></View>}>
              <AssetMenuItems asset={asset} />
            </ContextMenu>
          }>
            <View class="gap-1"><Text class="text-xs font-semibold text-popover-foreground">{asset.name}</Text><Text class="font-mono text-xs tabular-nums text-muted-foreground">{assetMetaLine(asset)}</Text></View>
          </HoverCard>
        );
      }}
    />
  );
}

function StageMedia(props: { activeAsset: () => LibraryAsset | null }) {
  const asset = () => props.activeAsset();
  const list = () => visible();
  const activeIndex = () => { const idx = list().findIndex((i) => i.id === asset()?.id); return idx < 0 ? 0 : idx; };
  const projectId = () => selectedProject()?.id;

  const renderItemBody = (item: LibraryAsset) => {
    if (failed()[item.path] !== undefined) return <View class="h-full w-full items-center justify-center"><Glyph name={kindIcon(item.kind)} size={40} color="muted-foreground" /></View>;
    if (item.id !== asset()?.id) {
      const thumb = item.kind === "image" ? thumbOf(item) : posterOf(item);
      return thumb ? <Image src={thumb} class="h-full w-full" style={{ objectFit: "contain" }} /> : <View class="h-full w-full items-center justify-center"><Glyph name={kindIcon(item.kind)} size={32} color="muted-foreground" /></View>;
    }
    if (item.kind === "model" && projectId()) return <View class="h-full w-full p-2" accessibilityLabel={`stage-model ${item.id}`}><ModelViewer projectId={projectId()!} assetId={item.id} onStats={(stats) => modelStats.set(stats)} /></View>;
    if (item.kind === "image") {
      if (fullOf(item)) {
        return <Image accessibilityLabel={`stage-image ${item.id}`} src={fullOf(item)} class="h-full w-full" style={{ objectFit: "contain" }} onLoad={(e) => dimensions.set({ ...dimensions(), [item.id]: { width: Math.round(e.size.width), height: Math.round(e.size.height) } })} onError={(e) => failed.set({ ...failed(), [item.path]: e.message })} />;
      }
      return <View class="h-full w-full items-center justify-center gap-2" accessibilityLabel={`stage-image-loading ${item.id}`}><Glyph name={mediaReadOf(item.id, projectId() ?? "") === "loading" ? "Loader2" : "Images"} size={36} color="muted-foreground" /></View>;
    }
    if (item.kind === "video" || item.kind === "audio") {
      const pid = projectId() ?? "";
      const src = assetUrlFor(item.id, pid);
      const urlError = mediaUrlErrorFor(item.id, pid);
      const poster = item.kind === "video" ? posterOf(item) : "";
      if (item.kind === "video") {
        return src ? (
          <Video accessibilityLabel={`stage-video ${item.id}`} src={src} poster={poster || undefined} repeat muted controls paused={false} class="h-full w-full" onError={(e) => failed.set({ ...failed(), [item.path]: e.message })} />
        ) : (
          <View accessibilityLabel={`stage-video-fallback ${item.id}`} class="relative h-full w-full items-center justify-center gap-2 p-3">
            {poster ? <Image accessibilityLabel={`poster ${item.id}`} src={poster} class="h-full w-full" style={{ objectFit: "contain" }} /> : <Glyph name="FileVideo" size={40} color="muted-foreground" />}
            <View class="absolute bottom-2 end-2">{urlError === null ? <Text class="text-xs text-muted-foreground">{t("tui.loading")}</Text> : <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel={`stage-video-open ${item.id}`} onPress={() => openPath("viewer", item.path)} />}</View>
          </View>
        );
      }
      return (
        <View accessibilityLabel={`stage-audio ${item.id}`} class="h-full w-full items-center justify-center gap-2 p-4">
          <Glyph name="AudioLines" size={40} color="muted-foreground" />
          {src ? <Video accessibilityLabel={`audio ${item.id}`} src={src} controls paused={false} class="h-12 w-full" onError={(e) => failed.set({ ...failed(), [item.path]: e.message })} /> : urlError === null ? <Text class="text-xs text-muted-foreground">{t("tui.loading")}</Text> : <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel={`stage-audio-open ${item.id}`} onPress={() => openPath("viewer", item.path)} />}
        </View>
      );
    }
    return <View accessibilityLabel={`stage-none ${item.id}`} class="h-full w-full items-center justify-center p-4"><Glyph name={kindIcon(item.kind)} size={40} color="muted-foreground" /></View>;
  };

  if (!asset()) return null;
  return (
    <View accessibilityLabel="viewer-stage" class={`relative w-full overflow-hidden border border-border/60 bg-muted/20 ${round("card")}`} style={{ height: asset()!.kind === "model" ? 280 : 220 }}>
      {checkerboard() && asset()!.kind === "image" ? (
        <View class="absolute inset-0 flex-col overflow-hidden" accessibilityLabel="viewer-checkerboard">
          {[0, 1, 2, 3].map((r) => <View class="flex-1 flex-row">{[0, 1, 2, 3, 4, 5].map((c) => <View class={`flex-1 ${(r + c) % 2 === 0 ? "bg-muted/70" : "bg-background/70"}`} />)}</View>)}
        </View>
      ) : null}
      <Carousel accessibilityLabel="viewer-stage-carousel" index={activeIndex()} looping={list().length > 1} onChange={(e) => { const n = list()[e.index]; if (n && n.id !== asset()?.id) picked.set(n.id); }} class="relative h-full w-full">
        <CarouselContent class="h-full w-full">
          {list().map((item) => <CarouselItem accessibilityLabel={item.name} class="h-full w-full shrink-0 items-center justify-center">{renderItemBody(item)}</CarouselItem>)}
        </CarouselContent>
        {list().length > 1 && asset()!.kind !== "model" ? (
          <View class="absolute inset-0 flex-row items-center justify-between px-1.5" style={{ pointerEvents: "box-none" }}>
            <Tip tip={fullTip(t("viewer.previous"))}><CarouselPrevious accessibilityLabel={t("viewer.previous")} class={`size-7 items-center justify-center border border-border bg-background/90 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}><Glyph name="ArrowLeft" size={14} color="foreground" /></CarouselPrevious></Tip>
            <Tip tip={fullTip(t("viewer.next"))}><CarouselNext accessibilityLabel={t("viewer.next")} class={`size-7 items-center justify-center border border-border bg-background/90 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}><Glyph name="ArrowRight" size={14} color="foreground" /></CarouselNext></Tip>
          </View>
        ) : null}
      </Carousel>
    </View>
  );
}

function SliceTabContent(props: { activeAsset: () => LibraryAsset | null }) {
  const view = (): RecipeView | null => recipeView();
  const preview = (): SlicePreview | null => slicePreview();
  const mine = () => preview() !== null && view() !== null && preview()!.assetId === view()!.assetId;
  const draws = () => mine() && drawable(preview());
  const error = () => (mine() ? preview()!.error : null);
  const refused = () => mine() && preview()!.mime !== null && !drawable(preview());
  const waiting = () => mine() && preview()!.loading;
  const updateEdge = (key: (typeof SLICE_EDGES)[number][0], rawVal: number) => { setSliceInset(key, String(Math.max(0, Math.min(512, Math.round(rawVal))))); askSlicePreview(true); };
  const guidePx = (val: number, maxPx: number) => Math.min(maxPx, Math.max(4, Math.round(val / 3)));
  const stretchSrc = () => dataUriFromSource(preview()?.source) || (props.activeAsset() ? fullOf(props.activeAsset()!) : "");

  if (!showSliceTools()) return <Text class="text-xs text-muted-foreground">{t("ux.hint.viewerSlice")}</Text>;
  return (
    <View class="gap-3" accessibilityLabel="viewer-slice">
      <Text class="text-xs text-muted-foreground">{t("ux.hint.viewerSlice")}</Text>
      <View class="gap-2">
        {SLICE_EDGES.map(([key, short]) => {
          const val = () => view()?.slice[key] ?? 0;
          const disabled = () => view()?.saving === true || view()?.loading === true;
          return (
            <View class="flex-row items-center gap-2.5">
              <NumberStepField accessibilityLabel={`viewer-slice ${key}`} min={0} max={512} step={4} widthClass="w-28" value={val()} disabled={disabled()} prefix={<Text class="shrink-0 ps-2 pe-1 font-mono text-xs text-muted-foreground">{short}</Text>} onChange={(v) => { if (v !== null) updateEdge(key, v); }} />
              <SliderField inline accessibilityLabel={`viewer-slice-slider ${key}`} min={0} max={512} step={1} value={val()} disabled={disabled()} onChange={(v) => updateEdge(key, v)} widthClass="min-w-0 flex-1" />
            </View>
          );
        })}
      </View>
      <View class="flex-row items-center gap-2">
        <ActionButton icon="Save" label={t("common.save")} accessibilityLabel="viewer-slice-save" primary small disabled={view()?.saving === true || view()?.loading === true} onPress={() => { const cur = view(); if (cur) saveSlice(cur.projectId, cur.assetId, cur.slice); }} />
        {view()?.saving ? <Text accessibilityLabel="viewer-slice-saving" class="text-xs text-muted-foreground">{t("settings.saving")}</Text> : null}
      </View>
      {view()?.error ? <ErrorBanner label="viewer-slice-error" compact text={view()!.error!} /> : null}
      <View class="gap-2 border-t border-border/60 pt-2.5" accessibilityLabel="viewer-stretch">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-medium text-foreground">{t("viewer.stretch")}</Text>
          <Text accessibilityLabel="viewer-stretch-insets" class="font-mono text-xs tabular-nums text-muted-foreground">{view()?.slice ? `${view()!.slice.left} · ${view()!.slice.top} · ${view()!.slice.right} · ${view()!.slice.bottom}` : ""}</Text>
        </View>
        {draws() && stretchSrc() ? (
          <View accessibilityLabel="viewer-stretch-page" class={`items-center justify-center gap-2 bg-background/50 p-3 ${round("control")}`}>
            <View class={`relative h-28 w-44 overflow-hidden border border-border/80 bg-card ${round("control")}`}>
              <Image accessibilityLabel="viewer-stretch-image" src={stretchSrc()} class="h-full w-full" style={{ objectFit: "fill" }} />
              <View class="absolute inset-y-0 border-l border-dashed border-primary/70" style={{ left: guidePx(view()?.slice.left ?? 0, 72), pointerEvents: "none" }} />
              <View class="absolute inset-y-0 border-r border-dashed border-primary/70" style={{ right: guidePx(view()?.slice.right ?? 0, 72), pointerEvents: "none" }} />
              <View class="absolute inset-x-0 border-t border-dashed border-primary/70" style={{ top: guidePx(view()?.slice.top ?? 0, 44), pointerEvents: "none" }} />
              <View class="absolute inset-x-0 border-b border-dashed border-primary/70" style={{ bottom: guidePx(view()?.slice.bottom ?? 0, 44), pointerEvents: "none" }} />
            </View>
            <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel="viewer-stretch-open" onPress={() => openPath("viewer", props.activeAsset()?.path ?? "")} />
          </View>
        ) : null}
        {error() !== null ? <Text accessibilityLabel="viewer-stretch-error" class="text-xs text-destructive">{error() ?? t("common.none")}</Text> : null}
        {draws() || refused() || waiting() ? null : <ActionButton small icon="Eye" label={t("builder.preview")} accessibilityLabel="viewer-stretch-preview" onPress={() => askSlicePreview(false)} />}
      </View>
    </View>
  );
}

function MetadataTabContent(props: { activeAsset: () => LibraryAsset | null }) {
  const a = props.activeAsset();
  if (!a) return null;
  const recipe = recipeView()?.recipe ?? null;
  const none = t("common.none");
  const sources = (recipe?.sourceIds ?? []).length;
  const fileRows: (readonly [string, string | JSX.Element])[] = [
    [t("np.name"), a.name],
    [t("examples.section"), kindLabel(a.kind)],
    [t("integrations.local.size"), <Text class="font-mono text-xs tabular-nums text-foreground">{fmtBytes(a.size)}</Text>],
    ...(assetDims(a) ? [[t("builder.mediaImage"), <Text class="font-mono text-xs tabular-nums text-foreground">{assetDims(a)!}</Text>] as const] : []),
    ...(shortDate(a.mtime) ? [[t("settings.updated"), <Text class="font-mono text-xs tabular-nums text-foreground">{shortDate(a.mtime)}</Text>] as const] : []),
    [t("main.target.file"), <Tip tip={fullTip(a.path)}><Text class="line-clamp-2 min-w-0 font-mono text-xs text-foreground">{a.path}</Text></Tip>],
  ];
  return (
    <View class="gap-3">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="text-xs font-medium text-foreground">{t("ux.v2.studio.inspector")}</Text>
        <Menu placement="bottom" align="end" popupClass={MENU_POPUP} trigger={<Button hasPopup accessibilityLabel="viewer-actions-menu" class={`h-7 flex-row items-center gap-1 border border-border/80 bg-input/60 px-2 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}><Glyph name="Ellipsis" size={13} tone="neutral" /><Text class="text-xs font-medium text-foreground">{t("common.open")}</Text><Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" /></Button>}>
          <AssetMenuItems asset={a} />
        </Menu>
      </View>
      <SimpleTable label="viewer-metadata-table" columns={[{ label: t("plugins.details"), class: "w-24" }, { label: t("asset.result") }]} rows={fileRows} />
      {hasRecipe() ? (
        <View class="gap-1.5" accessibilityLabel="viewer-recipe">
          <Text class="text-xs font-medium text-foreground">{t("asset.recipe")}</Text>
          <SimpleTable
            label="viewer-recipe-table"
            columns={[{ label: t("asset.recipe"), class: "w-24" }, { label: t("asset.result") }]}
            rows={[
              [t("viewer.preset"), <Text accessibilityLabel="viewer-recipe-preset" class="text-xs text-foreground">{recipe?.presetId ?? none}</Text>],
              [t("viewer.workflow", "viewer"), <Text accessibilityLabel="viewer-recipe-workflow" class="text-xs text-foreground">{recipe?.workflowId ?? none}</Text>],
              [t("viewer.seed"), <Text accessibilityLabel="viewer-recipe-seed" class="font-mono text-xs text-foreground">{recipe?.seed ?? none}</Text>],
              [t("viewer.set"), <Text accessibilityLabel="viewer-recipe-set" class="text-xs text-foreground">{recipe?.setId ?? none}</Text>],
              [t("viewer.parent"), <Text accessibilityLabel="viewer-recipe-parent" class="text-xs text-foreground">{recipe?.parentId ?? none}</Text>],
              [t("viewer.sources"), <Text accessibilityLabel="viewer-recipe-sources" class="font-mono text-xs text-foreground">{sources > 0 ? String(sources) : none}</Text>],
              [t("viewer.licence"), <Text accessibilityLabel="viewer-recipe-licence" class="text-xs text-foreground">{recipe?.licence ?? none}</Text>],
              [t("viewer.prompt"), <Text accessibilityLabel="viewer-recipe-prompt" class="line-clamp-3 text-xs text-foreground">{recipe?.prompt ?? none}</Text>],
            ]}
          />
        </View>
      ) : null}
    </View>
  );
}

function AssetInspector(props: { activeAsset: () => LibraryAsset | null; requireSelection?: boolean }) {
  const asset = () => props.activeAsset();
  const currentTab = (): InspectorTab => (inspectorTab() === "slice" && asset()?.kind !== "image" ? "preview" : inspectorTab());
  const stats = () => (asset()?.kind === "model" ? modelStats() : null);

  return (
    <View class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
      {() => {
        const current = asset();
        if (current === null) {
          return (
            <View class="flex-1 items-center justify-center p-6">
              <EmptyState icon="Images" text={props.requireSelection ? t("ux.v2.studio.noSelection") : t("common.noResults")} label="viewer-no-selection" />
            </View>
          );
        }
        return (
          <View class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden" accessibilityLabel="viewer-detail">
            <View class="shrink-0 gap-0.5 border-b border-border/60 px-3 py-2">
              <View class="flex-row items-center gap-1.5">
                <Tip tip={current.path ? fullTip(current.path) : undefined} class="min-w-0 flex-1"><Text class="line-clamp-1 min-w-0 text-xs font-medium text-foreground">{current.name}</Text></Tip>
                <Badge text={kindLabel(current.kind)} />
              </View>
              <Text accessibilityLabel="viewer-size" class="line-clamp-1 font-mono text-xs tabular-nums text-muted-foreground">{assetMetaLine(current)}</Text>
            </View>
            <Tabs orientation="horizontal" accessibilityLabel="viewer-inspector-tabs" indicatorClass="bottom-0 h-0.5 rounded-full bg-primary" class="shrink-0 flex-row items-center gap-1 border-b border-border/70 px-2 pt-1">
              {([{ id: "preview", label: t("builder.preview"), disabled: false }, { id: "slice", label: t("asset.badge.slice"), disabled: current.kind !== "image" }, { id: "metadata", label: t("plugins.details"), disabled: false }] as const).map((tab) => (
                <Tab accessibilityLabel={`viewer-tab ${tab.id}`} selected={currentTab() === tab.id} disabled={tab.disabled} onPress={() => { if (!tab.disabled) inspectorTab.set(tab.id); }} class={`h-7 shrink-0 items-center justify-center px-2.5 text-xs font-medium hover:bg-accent/70 ${round("control")} ${FOCUS} ${DISABLED}`}>
                  <Text class={`text-xs font-medium ${currentTab() === tab.id ? "text-foreground" : "text-muted-foreground"}`}>{tab.label}</Text>
                </Tab>
              ))}
            </Tabs>
            <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-2.5 p-3" accessibilityLabel="viewer-scroll">
              {currentTab() === "preview" ? (
                <View class="gap-2.5">
                  <StageMedia activeAsset={asset} />
                  {stats() ? (
                    <View class="flex-row flex-wrap gap-3 px-0.5" accessibilityLabel="viewer-model-stats">
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.vertices")}: ${fmtInt(stats()!.vertices)}`}</Text>
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.faces")}: ${fmtInt(stats()!.triangles)}`}</Text>
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.animations")}: ${fmtInt(stats()!.animations)}`}</Text>
                    </View>
                  ) : null}
                  <ActionToolbar accessibilityLabel="viewer-detail-actions">
                    <ActionToolbarGroup>
                      <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel="viewer-open" onPress={() => openPath("viewer", current.path)} />
                      {current.kind === "image" ? <IconButton icon="Grid3x3" label="viewer-checkerboard" hint={t("model.grid")} tone={checkerboard() ? "primary" : "neutral"} size={GLYPH_SIZE.action} onPress={() => checkerboard.set(!checkerboard())} /> : null}
                    </ActionToolbarGroup>
                    {selectedProject() ? (
                      <>
                        <ActionToolbarSeparator />
                        <IconButton icon="Trash2" label="viewer-remove" hint={t("common.delete")} tone="destructive" size={GLYPH_SIZE.action} disabled={mediaOpBusy()} onPress={() => { const pid = selectedProject()?.id; if (pid) void confirmRemoveMedia(pid, current); }} />
                      </>
                    ) : null}
                  </ActionToolbar>
                  {failureFor("viewer", current.path) ? <Text accessibilityLabel="viewer-open-error" class="text-xs text-destructive">{failureFor("viewer", current.path) ?? ""}</Text> : null}
                  {mediaOpError() ? <ErrorBanner label="viewer-op-error" compact text={mediaOpError() ?? ""} /> : null}
                  {failed()[current.path] ? <Text accessibilityLabel="viewer-image-error" class="text-xs text-destructive">{failed()[current.path] ?? ""}</Text> : null}
                </View>
              ) : currentTab() === "slice" ? <SliceTabContent activeAsset={asset} /> : <MetadataTabContent activeAsset={asset} />}
            </Scroll>
          </View>
        );
      }}
    </View>
  );
}

export function connectViewer(): void {
  effect(() => {
    const target = requestedViewerAsset();
    if (target !== null) { kind.set("all"); query.set(""); picked.set(target); requestedViewerAsset.set(null); }
  });
  effect(() => { if (kind() !== "all" && !availableKinds().includes(kind() as (typeof KIND_FILTERS)[number])) kind.set("all"); });
  effect(() => { if (stage()?.kind !== "image" && inspectorTab() === "slice") inspectorTab.set("preview"); });
  effect(() => { if (viewerActive()) return keymap.bind({ left: () => step(-1), right: () => step(1) }, { when: "notEditing" }); });
  effect(() => {
    if (!viewerActive()) { modelStats.set(null); forgetRecipe(); forgetSlicePreview(); return; }
    const asset = stage();
    const pid = selectedProject()?.id ?? null;
    modelStats.set(null);
    requestRecipe(pid, asset?.id ?? null);
    untracked(() => {
      if (asset && asset.kind === "image") { requestMediaBytes(pid, asset.id, asset.size, true); prepareSlicePreview(pid, asset.id, asset.size, true); }
      else forgetSlicePreview();
      if (asset && (asset.kind === "video" || asset.kind === "audio") && pid) requestMediaUrl(pid, asset.id);
      if (asset && asset.kind === "video" && pid && !asset.poster && !videoPosters()[asset.id]) requestVideoFrame(pid, asset.id);
    });
  });
}

export function Viewer(props?: { requireSelection?: boolean; embedded?: boolean }) {
  const filled = () => selectedProject() !== null && assets().length > 0;
  const uikitActive = () => selectedProject() !== null && viewerUiKitMode();
  const horizontal = () => props?.embedded === true || panelState().width >= 600;
  const activeAsset = () => stageFor(props?.requireSelection === true);

  return (
    <View class="min-h-0 flex-1 flex-col gap-2 p-3" accessibilityLabel="panel-body-viewer">
      <View class="shrink-0 gap-2 border-b border-border/60 pb-2.5" accessibilityLabel="viewer-header-actions">
        <ActionToolbar accessibilityLabel="viewer-toolbar" class="flex-row flex-wrap items-center gap-1.5">
          {filled() && !uikitActive() ? <SearchField label="viewer-search" value={query()} onChange={(v) => query.set(v)} placeholder={t("common.search")} class="min-w-0 flex-1" /> : null}
          {selectedProject() !== null ? (
            <View accessibilityLabel="viewer-view-switch">
              <SegmentedChoice
                small
                field="viewer-view"
                value={uikitActive() ? "uikit" : viewMode()}
                options={[
                  { value: "cards", label: t("ux.rebuild.viewCards") },
                  { value: "table", label: t("ux.rebuild.viewTable") },
                  { value: "uikit", label: t("kit.title") },
                ]}
                onChange={(v) => {
                  if (v === "uikit") {
                    const pid = selectedProject()?.id ?? "";
                    if (pid) uiKitProjectId.set(pid);
                    viewerUiKitMode.set(true);
                    refreshLibrary();
                  } else {
                    viewerUiKitMode.set(false);
                    viewMode.set(v as ViewMode);
                  }
                }}
              />
            </View>
          ) : null}
          {selectedProject() !== null ? <ActionToolbarSeparator /> : null}
          <ActionToolbarGroup accessibilityLabel="viewer-actions">
            {selectedProject() ? <IconButton icon="Upload" label="viewer-upload" hint={t("builder.mediaAdd")} size={GLYPH_SIZE.action} disabled={mediaOpBusy()} onPress={() => { const id = selectedProject()?.id ?? ""; if (id) uploadMedia(id); }} /> : null}
            <IconButton icon="Sparkles" label="viewer-generate" hint={t("panel.generate")} size={GLYPH_SIZE.action} onPress={() => (props?.embedded ? openStudio("create") : openStudioCreate())} />
            <IconButton icon="RefreshCw" label="viewer-refresh" hint={t("common.refresh", "refreshAction")} size={GLYPH_SIZE.action} onPress={refreshLibrary} />
          </ActionToolbarGroup>
          {filled() && !uikitActive() ? <Text accessibilityLabel="viewer-count" class="ms-auto font-mono text-xs tabular-nums text-muted-foreground">{`${visible().length}/${assets().length}`}</Text> : null}
        </ActionToolbar>
        {filled() && !uikitActive() && availableKinds().length >= 2 ? (
          <ToggleGroup axis="horizontal" accessibilityLabel="viewer-kinds" class="flex-row flex-wrap gap-1">
            {(["all", ...availableKinds()] as const).map((value) => {
              const active = () => kind() === value;
              return (
                <Toggle accessibilityLabel={`viewer-kind ${value}`} pressed={active()} onChange={() => kind.set(value)} class={`h-8 flex-row items-center border px-2.5 ${active() ? "border-primary bg-primary/15" : "border-border/80 bg-input/60 hover:bg-accent"} ${round("control")} ${FOCUS} ${DISABLED}`}>
                  <Text class={`text-xs ${active() ? "font-medium text-primary" : "text-foreground"}`}>{filterLabel(value)}</Text>
                </Toggle>
              );
            })}
          </ToggleGroup>
        ) : null}
      </View>

      {uikitActive() ? (
        <View class="min-h-0 flex-1 flex-col overflow-hidden" accessibilityLabel="viewer-uikit-panel">
          <UiKitTab />
        </View>
      ) : !filled() ? (
        <View class="gap-2 py-4">
          <EmptyState icon="Images" label="viewer-empty" text={selectedProject() === null ? t("builder.noProject") : t("viewer.empty")} help={library().projectId === (selectedProject()?.id ?? null) ? library().reason ?? "" : ""} action={{ label: t("nav.explore"), icon: "ExternalLink", accessibilityLabel: "viewer-explore", onPress: () => openStudio("examples") }} />
          {library().projectId === (selectedProject()?.id ?? null) && library().reason ? <Text accessibilityLabel="viewer-reason" class="text-xs text-muted-foreground">{library().reason ?? ""}</Text> : null}
        </View>
      ) : visible().length === 0 ? (
        <Text class="p-3 text-xs text-muted-foreground">{t("common.noResults")}</Text>
      ) : (
        <ResizablePanelGroup axis={horizontal() ? "horizontal" : "vertical"} class="min-h-0 w-full min-w-0 flex-1" handleClass={horizontal() ? "w-px bg-border/80 hover:bg-primary/60" : "h-px bg-border/80 hover:bg-primary/60"} handleThumbClass={horizontal() ? "h-6 w-[3px] rounded-full bg-muted-foreground/60" : "w-6 h-[3px] rounded-full bg-muted-foreground/60"} handleAccessibilityLabel={t("ux.v2.studio.inspector")}>
          <ResizablePanel size={horizontal() ? (props?.embedded ? 320 : 250) : browserSplit()} minSize={horizontal() ? 200 : 120} maxSize={horizontal() ? 460 : 380} onResize={({ size }) => browserSplit.set(size)} class="min-h-0 min-w-0 overflow-hidden">
            {viewMode() === "table" ? (
              <AssetTable rows={sortedVisible()} selectedId={activeAsset()?.id ?? null} />
            ) : (
              <Scroll horizontal={!horizontal()} class={`h-full min-h-0 w-full flex-1 overflow-hidden bg-background/40 p-2 ${round("card")}`} contentClass="flex-row flex-wrap gap-2" accessibilityLabel="viewer-filmstrip">
                {visible().map((asset) => <FilmTile asset={asset} active={activeAsset()?.id === asset.id} />)}
              </Scroll>
            )}
          </ResizablePanel>
          <ResizablePanel minSize={240} class="min-h-0 min-w-0 overflow-hidden bg-background/20">
            <AssetInspector activeAsset={activeAsset} requireSelection={props?.requireSelection} />
          </ResizablePanel>
        </ResizablePanelGroup>
      )}
    </View>
  );
}
