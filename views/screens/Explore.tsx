/*
  The Explore screen: section navigation tree alongside a virtualized media gallery with crisp
  category filtering (Image | Video | 3D mesh | Panorama 360° | Audio) and split detail preview.
*/
import { Canvas, Clipboard, Image, List, Scroll, Text, Video, View, cleanup, effect, reduceMotion, signal, windowSize, type CanvasRenderingContext2D, type CanvasSize, type ViewRef } from "nsh";
import { Button, ContextMenu, MenuItem, MenuSeparator, Pagination, ResizablePanel, ResizablePanelGroup, Select, Toggle, ToggleGroup, Tree, type PaginationItemState, type TreeEntry, type TreeItem } from "nsh/base";
import { assetPath, columnsFor, exampleMediaUrl, fill, groupLabel, hasThumbnail, kindGlyph, sectionHint, sectionLabel, sectionTree, toRows } from "../explore";
import { requestExampleThumb, type ExampleThumbWhich } from "../explore-thumbs";
import { openPath } from "../fsopen";
import { draft as generatorDraft, openStudioCreate } from "../generate";
import { Glyph } from "../glyph";
import { ModelViewer } from "../ModelViewer";
import { centerWidth } from "../panels";
import { chooseGroup, chooseSection, closeAsset, group, listedAssets, notice, openAsset, openStudio, requestRefresh, screen, section, selectedAsset, snapshot, t, visibleAssets } from "../store";
import type { Asset } from "../types";
import { DataTable as SimpleTable } from "../ui/data";
import { SearchField, SegmentedTabs, SelectTrigger } from "../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, HintBox, IconButton, round, scopedTrack, Tip } from "../ui/kit";
import { DialogShell } from "../ui/overlays";
import { Badge, EmptyState } from "../ui/surfaces";
import { CloudAssets, cloudOpen } from "./ExternalAssets";
import { studioOpen } from "./PromptStudio";

const failed = signal<Record<string, string>>({});
const didFail = (id: string) => failed()[id] !== undefined;
const query = signal("");
const kindFilter = signal("all");
const page = signal(1);
const railWidth = signal(220);
const expandedSections = signal<string[]>([]);
const galleryWidth = signal(0);
const copiedPrompt = signal(false);
let copyResetTimer: ReturnType<typeof setTimeout> | null = null;

const PAGE_SIZE = 24;
const MENU_ITEM = `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-foreground hover:bg-accent focus:bg-accent ${round("control")}`;
const tree = () => sectionTree(listedAssets());

const availableKindOptions = (): { value: string; label: string }[] => {
  const list = visibleAssets();
  const defs: [string, string, (a: Asset) => boolean][] = [
    ["image", t("builder.mediaKind.image"), (a) => a.kind === "image" || a.kind === "gif"],
    ["video", t("examples.worldVideo"), (a) => a.kind === "video"],
    ["model", t("examples.worldMesh"), (a) => a.kind === "model"],
    ["panorama", t("ux.v2.studio.examplePanorama"), (a) => a.section === "world"],
    ["audio", t("builder.mediaKind.audio"), (a) => a.kind === "audio"],
  ];
  const present = defs.filter(([, , pred]) => list.some(pred));
  return present.length < 2 ? [] : [{ value: "all", label: t("examples.all") }, ...present.map(([value, label]) => ({ value, label }))];
};
const activeKindFilter = () => {
  const opts = availableKindOptions();
  const k = kindFilter();
  return k !== "all" && opts.some((o) => o.value === k) ? k : "all";
};
const filteredAssets = (): Asset[] => {
  const q = query().trim().toLowerCase();
  const k = activeKindFilter();
  return visibleAssets().filter((a) => {
    if (k === "image" && a.kind !== "image" && a.kind !== "gif") return false;
    if (k === "video" && a.kind !== "video") return false;
    if (k === "model" && a.kind !== "model") return false;
    if (k === "panorama" && a.section !== "world") return false;
    if (k === "audio" && a.kind !== "audio") return false;
    return q === "" || [a.title, a.section, a.group, a.kind, a.workflow, a.model ?? ""].some((s) => s.toLowerCase().includes(q));
  });
};
const totalPages = () => Math.max(1, Math.ceil(filteredAssets().length / PAGE_SIZE));
const currentPage = () => Math.min(Math.max(1, page()), totalPages());
const pagedAssets = () => filteredAssets().slice((currentPage() - 1) * PAGE_SIZE, currentPage() * PAGE_SIZE);

function selectExploreSection(sectionId: string | null): void {
  chooseSection(sectionId);
  page.set(1);
  if (!sectionId) return;
  const entry = tree().find((item) => item.id === sectionId);
  const nodeId = `section:${sectionId}`;
  if (entry && entry.groups.length > 1 && !expandedSections().includes(nodeId)) expandedSections.set([...expandedSections(), nodeId]);
}
function activateTreeNode(nodeId: string): void {
  if (nodeId === "all") return selectExploreSection(null);
  if (nodeId.startsWith("section:")) return selectExploreSection(nodeId.slice(8));
  if (nodeId.startsWith("group:")) {
    const rest = nodeId.slice(6);
    const slash = rest.indexOf("/");
    if (slash > 0) { chooseGroup(rest.slice(0, slash), rest.slice(slash + 1)); page.set(1); }
  }
}
const selectedTreeNode = () => (section() === null ? "all" : group() !== null ? `group:${section()}/${group()}` : `section:${section()}`);
const treeItems = (): TreeItem[] => [
  { id: "all", label: t("examples.all") },
  ...tree().map((entry) => ({
    id: `section:${entry.id}`,
    label: sectionLabel(entry.id),
    children: entry.groups.length > 1 ? entry.groups.map((g) => ({ id: `group:${entry.id}/${g.id}`, label: groupLabel(g.id) })) : undefined,
  })),
];

async function copyPromptText(promptText: string): Promise<void> {
  if (!promptText.trim()) return;
  try {
    await Clipboard.writeText(promptText);
    copiedPrompt.set(true);
    notice.set({ text: t("notes.copied") });
    if (copyResetTimer !== null) clearTimeout(copyResetTimer);
    copyResetTimer = setTimeout(() => copiedPrompt.set(false), 1800);
  } catch { notice.set({ text: t("notes.error") }); }
}

function openAssetInGenerator(entry: Asset): void {
  const cat = entry.kind === "audio" ? "audio" : entry.kind === "model" ? "3d" : entry.kind === "video" || entry.kind === "gif" ? "motion" : entry.section === "world" || entry.section === "texture" ? "environment" : entry.section === "pixel" || entry.section === "game3d" ? "characters" : "ui";
  closeAsset();
  openStudioCreate(cat);
  if (screen() === "studio" || screen() === "explore") openStudio("create");
  generatorDraft.set(entry.prompt);
}

function Rail() {
  const track = scopedTrack();
  const rowCls = (active: boolean) => `h-8 min-w-0 flex-1 flex-row items-center gap-2 px-2 text-start ${active ? "bg-primary/10 hover:bg-primary/15" : "hover:bg-accent/60"} ${round("control")} ${FOCUS} ${DISABLED}`;
  const lblCls = (active: boolean) => `min-w-0 flex-1 truncate text-xs ${active ? "font-semibold text-primary" : "font-medium text-foreground"}`;
  const cntCls = (active: boolean) => `shrink-0 font-mono text-xs tabular-nums ${active ? "text-primary" : "text-muted-foreground"}`;
  return (
    <View class="h-full min-h-0 w-full min-w-0 flex-col overflow-hidden p-2" accessibilityLabel="explore-rail" ref={track("explore:rail")}>
      <Tree
        accessibilityLabel={t("examples.section")} items={treeItems()} expanded={expandedSections()} selected={selectedTreeNode()} reveal
        class="min-h-0 flex-1" listClass="gap-0.5 pb-2" itemClass={`min-w-0 ${round("control")} ${FOCUS}`}
        onExpandedChange={(e) => expandedSections.set(e.expanded)} onSelectedChange={(e) => activateTreeNode(e.selected)} onAction={(e) => activateTreeNode(e.id)}
        renderItem={(entry: TreeEntry) => {
          if (entry.id === "all") {
            const active = () => section() === null;
            return (
              <View class="h-8 w-full min-w-0 flex-row items-center gap-0.5 px-1">
                <View class="w-5 shrink-0 items-center justify-center"><Glyph name="Grid3x3" size={13} tone={active() ? "primary" : "neutral"} /></View>
                <Button accessibilityLabel="explore-section all" selected={active()} onPress={() => selectExploreSection(null)} class={rowCls(active())}>
                  <Text class={lblCls(active())}>{t("examples.all")}</Text><Text class={cntCls(active())}>{String(listedAssets().length)}</Text>
                </Button>
              </View>
            );
          }
          if (entry.id.startsWith("section:")) {
            const secId = entry.id.slice(8);
            const secEntry = () => tree().find((item) => item.id === secId);
            const hasGroups = () => (secEntry()?.groups.length ?? 0) > 1;
            const isExpanded = () => expandedSections().includes(entry.id);
            const active = () => section() === secId && group() === null;
            return (
              <View class="h-8 w-full min-w-0 flex-row items-center gap-0.5 px-1">
                <View class="w-5 shrink-0 items-center justify-center">
                  {hasGroups() ? <IconButton icon={isExpanded() ? "ChevronDown" : "ChevronRight"} label={`explore-toggle ${secId}`} hint={isExpanded() ? t("examples.collapse") : t("examples.expand")} color="muted-foreground" size={12} onPress={() => expandedSections.set(isExpanded() ? expandedSections().filter((x) => x !== entry.id) : [...expandedSections(), entry.id])} /> : null}
                </View>
                <Button accessibilityLabel={`explore-section ${secId}`} selected={active()} onPress={() => selectExploreSection(secId)} class={rowCls(active())}>
                  <Text class={lblCls(active())}>{sectionLabel(secId)}</Text><Text class={cntCls(active())}>{String(secEntry()?.total ?? 0)}</Text>
                </Button>
              </View>
            );
          }
          const rest = entry.id.slice(6);
          const slash = rest.indexOf("/");
          const secId = slash > 0 ? rest.slice(0, slash) : "";
          const grpId = slash > 0 ? rest.slice(slash + 1) : rest;
          const grpCount = () => tree().find((item) => item.id === secId)?.groups.find((g) => g.id === grpId)?.count ?? 0;
          const active = () => section() === secId && group() === grpId;
          return (
            <View class="ms-5 border-l border-border/60 ps-1.5">
              <Button accessibilityLabel={`explore-group ${secId}/${grpId}`} selected={active()} onPress={() => { chooseGroup(secId, grpId); page.set(1); }} class={rowCls(active())}>
                <Text class={lblCls(active())}>{groupLabel(grpId)}</Text><Text class={cntCls(active())}>{String(grpCount())}</Text>
              </Button>
            </View>
          );
        }}
      />
    </View>
  );
}

function Header(props: { embedded?: boolean }) {
  const track = scopedTrack();
  const kindOptions = () => availableKindOptions();
  const sectionEntry = () => (section() === null ? undefined : tree().find((item) => item.id === section()));
  return (
    <View class="shrink-0 border-b border-border/70 px-6 py-3" accessibilityLabel="explore-header" ref={track("explore:header")}>
      <View class="mx-auto w-full max-w-6xl gap-2.5">
        <View class="flex-row flex-wrap items-center justify-between gap-3">
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="flex-row items-center gap-2">
              <Text class="line-clamp-1 text-sm font-semibold text-foreground" accessibilityLabel="explore-title">{section() === null ? t("examples.title") : sectionLabel(section() ?? "")}</Text>
              <Text accessibilityLabel="explore-count" class="font-mono text-xs tabular-nums text-muted-foreground">{fill(t("examples.count"), { count: filteredAssets().length })}</Text>
            </View>
            <Text class="line-clamp-1 text-xs text-muted-foreground" accessibilityLabel="explore-lede">{section() === null ? t("ux.rebuild.exploreSubtitle") : sectionHint(section() ?? "")}</Text>
          </View>
          <ActionToolbar accessibilityLabel="explore-toolbar">
            {!props.embedded ? (
              <>
                <ActionToolbarGroup>
                  <ActionButton small icon="Sparkles" label={t("asset.promptStudio")} accessibilityLabel="explore-studio" onPress={() => studioOpen.set(true)} />
                  <ActionButton small icon="Cloud" label={t("examples.cloud")} accessibilityLabel="explore-cloud" onPress={() => cloudOpen.set(true)} />
                </ActionToolbarGroup>
                <ActionToolbarSeparator />
              </>
            ) : null}
            <IconButton icon="RefreshCw" label="explore-refresh" hint={t("common.refresh", "refreshAction")} size={13} onPress={requestRefresh} />
          </ActionToolbar>
        </View>
        <View class="w-full" accessibilityLabel="explore-filters">
          <ActionToolbar accessibilityLabel="explore-filter-toolbar" class="w-full flex-row flex-wrap items-center gap-2">
            <SearchField label="explore-search" value={query()} onChange={(v) => { query.set(v); page.set(1); }} placeholder={t("examples.cloudSearch")} class="min-w-44 max-w-72 flex-1" />
            {kindOptions().length > 0 ? (
              <ToggleGroup axis="horizontal" accessibilityLabel="explore-kind" class="flex-row flex-wrap items-center gap-1">
                {kindOptions().map((opt) => {
                  const pressed = () => activeKindFilter() === opt.value;
                  return (
                    <Toggle accessibilityLabel={`explore-kind-${opt.value}`} pressed={pressed()} onChange={() => { kindFilter.set(opt.value); page.set(1); }} class={`h-8 flex-row items-center border px-2.5 text-xs font-medium ${round("control")} ${FOCUS} ${DISABLED} ${pressed() ? "border-primary/50 bg-primary/12 text-primary" : "border-border/80 bg-input/60 text-muted-foreground hover:bg-accent"}`}>
                      <Text class={`text-xs font-medium ${pressed() ? "text-primary" : "text-foreground"}`}>{opt.label}</Text>
                    </Toggle>
                  );
                })}
              </ToggleGroup>
            ) : null}
            {sectionEntry() && sectionEntry()!.groups.length > 1 ? (
              <Select
                accessibilityLabel={`explore-groups ${sectionEntry()!.id}`} value={group() ?? "__all__"}
                items={[{ value: "__all__", title: t("examples.all") }, ...sectionEntry()!.groups.map((g) => ({ value: g.id, title: `${groupLabel(g.id)} (${g.count})` }))]}
                onChange={(e) => { const sid = sectionEntry()?.id; if (!sid) return; if (e.value === null || e.value === "__all__") chooseSection(sid); else chooseGroup(sid, e.value); page.set(1); }}
                popupClass={`z-50 min-w-44 max-h-72 border border-border bg-popover p-1 shadow-md ${round("card")}`}
                itemClass={`flex-row items-center justify-between px-2.5 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-primary/10 selected:text-primary ${round("control")}`}
                trigger={<SelectTrigger compact class="min-w-36" textClass="text-xs font-medium" value={group() === null ? t("examples.all") : groupLabel(group()!)} />}
              />
            ) : null}
          </ActionToolbar>
        </View>
      </View>
    </View>
  );
}

function Picture(props: { asset: () => Asset; glyph: number; fit: "contain" | "cover"; label: string; which?: ExampleThumbWhich }) {
  const src = () => requestExampleThumb(props.asset(), props.which ?? "thumb");
  return src() === null || didFail(props.asset().id) ? (
    <View accessibilityLabel={`tile ${props.asset().id}`} class="h-full w-full items-center justify-center bg-muted/30 p-2"><Glyph name={kindGlyph(props.asset().kind)} size={props.glyph} color="muted-foreground" /></View>
  ) : (
    <Image accessibilityLabel={`${props.label} ${props.asset().id}`} src={src()!} style={{ width: "100%", height: "100%", objectFit: props.fit }} onError={(e) => failed.set({ ...failed(), [props.asset().id]: e.message })} />
  );
}

/** Grid media: NEVER mounts `<Video>` in grid cards — video assets render `<Picture>` + Play badge only. */
function CardMedia(props: { asset: () => Asset; panoramic: boolean }) {
  const kind = () => props.asset().kind;
  const fit = () => (props.panoramic ? "cover" : "contain");
  if (kind() === "video" || kind() === "audio") {
    const isVideo = kind() === "video";
    return (
      <View class="h-full w-full" accessibilityLabel={`${isVideo ? "card-video" : "card-audio"} ${props.asset().id}`}>
        <Picture asset={props.asset} glyph={28} fit={isVideo ? fit() : "cover"} label="image" which="thumb" />
        {requestExampleThumb(props.asset(), "thumb") !== null ? (
          <View class="absolute inset-0 items-center justify-center bg-black/20"><View class="size-10 items-center justify-center rounded-full bg-black/55"><Glyph name={isVideo ? "Play" : "AudioLines"} size={16} color="foreground" /></View></View>
        ) : null}
      </View>
    );
  }
  return <Picture asset={props.asset} glyph={28} fit={fit()} label={kind() === "gif" ? "gif" : "image"} which={kind() === "gif" && !reduceMotion() ? "file" : "thumb"} />;
}

function Card(props: { asset: Asset }) {
  const asset = () => props.asset;
  const panoramic = () => asset().section === "world" && asset().kind === "image";
  const wf = () => asset().workflow.replace(/^comfy-/, "");
  let node: ViewRef | null = null;
  cleanup(() => {
    node = null;
  });
  return (
    <View class="min-w-0 flex-1">
      <ContextMenu
        popupClass={`z-50 min-w-44 border border-border bg-popover p-1 text-popover-foreground shadow-md ${round("card")}`}
        trigger={
          <Button ref={(ref) => { node = ref; }} accessibilityLabel={`asset ${asset().title}`} onPress={() => openAsset(asset().id, () => node?.focus())} class={`w-full min-w-0 overflow-hidden border border-border/60 bg-card hover:border-primary/40 hover:bg-accent/40 ${round("card")} ${FOCUS} ${DISABLED}`}>
            <View class="w-full overflow-hidden bg-muted/20" style={{ aspectRatio: "4/3" }}>
              <CardMedia asset={asset} panoramic={panoramic()} />
              {asset().kind === "image" ? null : <View class="absolute end-2 top-2"><Badge text={asset().kind.toUpperCase()} tone="info" background /></View>}
            </View>
            <View class="min-w-0 gap-0.5 px-3 py-2">
              <Text class="line-clamp-1 text-xs font-medium text-foreground">{asset().title}</Text>
              <Text class="line-clamp-1 text-xs text-muted-foreground">{wf() ? `${groupLabel(asset().group)} · ${wf()}` : groupLabel(asset().group)}</Text>
            </View>
          </Button>
        }
      >
        <MenuItem onSelect={() => openAsset(asset().id, () => node?.focus())} class={MENU_ITEM}><Glyph name="Eye" size={13} tone="neutral" /><Text class="text-xs text-foreground">{t("common.open")}</Text></MenuItem>
        <MenuItem disabled={!asset().prompt.trim()} onSelect={() => void copyPromptText(asset().prompt)} class={MENU_ITEM}><Glyph name="Copy" size={13} tone="neutral" /><Text class="text-xs text-foreground">{t("notes.copy")}</Text></MenuItem>
        <MenuSeparator class="my-1 h-px bg-border" />
        <MenuItem onSelect={() => openAssetInGenerator(asset())} class={MENU_ITEM}><Glyph name="Wand2" size={13} tone="primary" /><Text class="text-xs text-foreground">{t("asset.generatorOpen")}</Text></MenuItem>
      </ContextMenu>
    </View>
  );
}

function Gallery() {
  const room = () => Math.max(0, Math.min(galleryWidth() > 0 ? galleryWidth() : centerWidth(), 1152) - 48);
  const columns = () => columnsFor(room());
  const rows = () => toRows(pagedAssets(), columns());
  return (
    <View class="min-h-0 flex-1">
      <List<Asset[]>
        accessibilityLabel="explore-gallery" class="mx-auto min-h-24 w-full max-w-6xl flex-1 px-6 pt-4"
        onLayout={(e) => galleryWidth.set(Math.round(e.bounds.size.width))} each={rows()} estimatedItemSize={248}
        keyExtractor={(row) => `${columns()}:${currentPage()}:${row[0]?.id ?? ""}`}
        empty={() => <View class="items-start gap-2 py-6"><EmptyState icon="Image" text={t("examples.empty")} label="explore-empty" /><Text class="text-xs text-muted-foreground">{t("examples.emptyHint")}</Text></View>}
      >
        {(row) => (
          <View class="flex-row gap-4 pb-4">
            {row().map((asset) => <Card asset={asset} />)}
            {Array.from({ length: columns() - row().length }, () => <View class="min-w-0 flex-1" />)}
          </View>
        )}
      </List>
      {totalPages() > 1 ? (
        <View class="shrink-0 flex-row items-center justify-center border-t border-border/70 px-6 py-2.5" accessibilityLabel="explore-pagination">
          <Pagination
            page={currentPage()} totalPages={totalPages()} visiblePages={5} accessibilityLabel="explore-pagination-nav"
            previousAccessibilityLabel={t("common.back")} nextAccessibilityLabel={t("setup.continue")} onChange={(e) => page.set(e.page)}
            class="flex-row items-center gap-1"
            itemClass={`h-8 min-w-8 flex-row items-center justify-center border border-border/70 bg-card px-2 text-xs font-medium text-foreground hover:bg-accent selected:border-primary selected:bg-primary/10 selected:text-primary disabled:opacity-40 ${round("control")} ${FOCUS}`}
            renderItem={(item: PaginationItemState) =>
              item.kind === "previous" ? <Glyph name="ChevronLeft" size={14} tone="neutral" /> :
              item.kind === "next" ? <Glyph name="ChevronRight" size={14} tone="neutral" /> :
              item.kind === "ellipsis" ? <Text class="text-xs text-muted-foreground">…</Text> :
              <Text class={`font-mono text-xs tabular-nums ${item.current ? "font-semibold text-primary" : "text-foreground"}`}>{String(item.page)}</Text>
            }
          />
        </View>
      ) : null}
    </View>
  );
}

function VideoPlayback(props: { asset: () => Asset; world?: boolean }) {
  const painted = signal(false);
  const error = signal("");
  const poster = () => requestExampleThumb(props.asset(), "thumb");
  const mediaUrl = () => exampleMediaUrl(props.asset());
  if (!props.world && reduceMotion()) return <Picture asset={props.asset} glyph={48} fit="contain" label="detail" which="thumb" />;
  const posterLabel = props.world ? "world-video-poster" : `poster ${props.asset().id}`;
  return (
    <View class="relative h-full w-full items-center justify-center" accessibilityLabel={props.world ? undefined : `detail-video ${props.asset().id}`}>
      {mediaUrl() !== null && error() === "" ? (
        <>
          {poster() && !painted() ? <Image accessibilityLabel={posterLabel} src={poster()!} class="absolute inset-0 h-full w-full" style={{ objectFit: "contain" }} /> : null}
          <Video accessibilityLabel={props.world ? "world-video" : `video ${props.asset().id}`} src={mediaUrl()!} repeat muted controls={!props.world} paused={false} class="h-full w-full" onLoad={() => painted.set(true)} onError={(e) => error.set(e.message)} />
        </>
      ) : (
        <View class="relative h-full w-full items-center justify-center gap-3">
          {poster() ? <Image accessibilityLabel={posterLabel} src={poster()!} class="h-full w-full" style={{ objectFit: "contain" }} /> : <Picture asset={props.asset} glyph={48} fit="contain" label="poster" which="thumb" />}
          <View class="absolute bottom-2 end-2 flex-row items-center gap-2">
            {error() ? <Text accessibilityLabel={props.world ? "world-video-error" : `video-error ${props.asset().id}`} class="text-xs text-destructive">{error()}</Text> : null}
            <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel={props.world ? "world-video-open" : `video-open ${props.asset().id}`} disabled={props.asset().file === ""} onPress={() => openPath("viewer", assetPath(props.asset()))} />
          </View>
        </View>
      )}
    </View>
  );
}

function AudioMedia(props: { asset: () => Asset }) {
  const error = signal("");
  const mediaUrl = () => exampleMediaUrl(props.asset());
  return (
    <View class="flex h-full w-full flex-col items-center justify-center gap-3" accessibilityLabel={`detail-audio ${props.asset().id}`}>
      <View class="min-h-0 w-full flex-1 items-center justify-center">
        {!hasThumbnail(props.asset()) ? <View accessibilityLabel={`tile ${props.asset().id}`} class="h-full w-full items-center justify-center"><Glyph name="AudioLines" size={48} color="muted-foreground" /></View> : <Picture asset={props.asset} glyph={48} fit="contain" label="detail" which="thumb" />}
      </View>
      {mediaUrl() !== null && error() === "" ? (
        <Video accessibilityLabel={`audio ${props.asset().id}`} src={mediaUrl()!} controls paused={false} class="h-12 w-full" onError={(e) => error.set(e.message)} />
      ) : (
        <View class="flex-row items-center gap-2">
          {error() ? <Text accessibilityLabel={`audio-error ${props.asset().id}`} class="text-xs text-destructive">{error()}</Text> : null}
          <ActionButton small icon="ExternalLink" label={t("builder.pinOpen")} accessibilityLabel={`audio-open ${props.asset().id}`} disabled={props.asset().file === ""} onPress={() => openPath("viewer", assetPath(props.asset()))} />
        </View>
      )}
    </View>
  );
}

const TWO_PI = Math.PI * 2;
const PANO_DEFAULT_FOV = 1.2;
const PANO_MIN_FOV = 0.45;
const PANO_MAX_FOV = 2.0;
const PANO_COLS = 20;
const PANO_ROWS = 10;
const clampNumber = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));
let lastRawPanoramaSrc = "";
let lastFlatPanoramaSrc = "";

/** Materializes a flat QuickJS string via `String.fromCharCode` so `nsh-js` 0.9.0 `CanvasRenderingContext2D.drawImage` never drops a rope string. */
function flatStr(value: string): string {
  if (!value.length) return "";
  const parts: string[] = [];
  for (let start = 0; start < value.length; start += 4096) {
    const end = Math.min(value.length, start + 4096);
    const codes = new Array<number>(end - start);
    for (let i = start; i < end; i++) codes[i - start] = value.charCodeAt(i);
    parts.push(String.fromCharCode(...codes));
  }
  return parts.length === 1 ? parts[0]! : parts.join("");
}

function drawPanorama(cx: CanvasRenderingContext2D, size: CanvasSize, imageSrc: string, iw: number, ih: number, yaw: number, pitch: number, fov: number): void {
  const { width: w, height: h } = size;
  cx.clearRect(0, 0, w, h);
  if (w < 4 || h < 4 || iw <= 0 || ih <= 0) return;
  const flatSrc = imageSrc === lastRawPanoramaSrc ? lastFlatPanoramaSrc : ((lastRawPanoramaSrc = imageSrc), (lastFlatPanoramaSrc = flatStr(imageSrc)));
  if (!flatSrc.length) return;
  const halfTan = Math.tan(fov * 0.5);
  const aspect = w / h;
  const cp = Math.cos(pitch);
  const sp = Math.sin(pitch);
  const projectUv = (nx: number, ny: number): [number, number] => {
    const sx = (nx - 0.5) * 2 * halfTan * aspect;
    const sy = (0.5 - ny) * 2 * halfTan;
    const ry = sy * cp + sp;
    const rz = -sy * sp + cp;
    const len = Math.hypot(sx, ry, rz) || 1;
    const uRaw = Math.atan2(sx / len, rz / len) / TWO_PI + 0.5 + yaw / TWO_PI;
    return [((uRaw % 1) + 1) % 1, Math.acos(clampNumber(ry / len, -1, 1)) / Math.PI];
  };
  const dw = w / PANO_COLS;
  const dh = h / PANO_ROWS;
  const maxSx = Math.max(0, iw - 1);
  const maxSy = Math.max(0, ih - 1);
  for (let row = 0; row < PANO_ROWS; row++) {
    const ny0 = row / PANO_ROWS;
    const ny1 = (row + 1) / PANO_ROWS;
    const dy = ny0 * h;
    for (let col = 0; col < PANO_COLS; col++) {
      const nx0 = col / PANO_COLS;
      const nx1 = (col + 1) / PANO_COLS;
      const dx = nx0 * w;
      const [u00, v00] = projectUv(nx0, ny0);
      const [u10, v10] = projectUv(nx1, ny0);
      const [u01, v01] = projectUv(nx0, ny1);
      const [u11, v11] = projectUv(nx1, ny1);
      const vMin = Math.min(v00, v10, v01, v11);
      const vMax = Math.max(v00, v10, v01, v11);
      const sy = clampNumber(vMin * ih, 0, maxSy);
      const sh = clampNumber((vMax - vMin) * ih, 1, ih - sy);
      const uMin = Math.min(u00, u10, u01, u11);
      const uMax = Math.max(u00, u10, u01, u11);
      if (uMax - uMin <= 0.5) {
        const sx = clampNumber(uMin * iw, 0, maxSx);
        cx.drawImage(flatSrc, sx, sy, clampNumber((uMax - uMin) * iw, 1, iw - sx), sh, dx, dy, dw + 0.75, dh + 0.75);
      } else {
        const [w00, w10, w01, w11] = [u00, u10, u01, u11].map((u) => (u < 0.5 ? u + 1 : u)) as [number, number, number, number];
        const wMin = Math.min(w00, w10, w01, w11);
        const wMax = Math.max(w00, w10, w01, w11);
        if (wMax - wMin <= 0.5 && wMin < 1 && wMax > 1) {
          const fracLow = clampNumber((wMax - 1) / (wMax - wMin), 0, 1);
          const sxHigh = clampNumber(wMin * iw, 0, maxSx);
          const swHigh = clampNumber((1 - wMin) * iw, 1, iw - sxHigh);
          const swLow = clampNumber((wMax - 1) * iw, 1, iw);
          if (w10 + w11 >= w00 + w01) {
            const wHigh = dw * (1 - fracLow);
            if (wHigh > 0.25) cx.drawImage(flatSrc, sxHigh, sy, swHigh, sh, dx, dy, wHigh + 0.75, dh + 0.75);
            if (dw - wHigh > 0.25) cx.drawImage(flatSrc, 0, sy, swLow, sh, dx + wHigh, dy, dw - wHigh + 0.75, dh + 0.75);
          } else {
            const wLow = dw * fracLow;
            if (wLow > 0.25) cx.drawImage(flatSrc, 0, sy, swLow, sh, dx, dy, wLow + 0.75, dh + 0.75);
            if (dw - wLow > 0.25) cx.drawImage(flatSrc, sxHigh, sy, swHigh, sh, dx + wLow, dy, dw - wLow + 0.75, dh + 0.75);
          }
        } else {
          const sx = clampNumber(uMin * iw, 0, maxSx);
          cx.drawImage(flatSrc, sx, sy, clampNumber((uMax - uMin) * iw, 1, iw - sx), sh, dx, dy, dw + 0.75, dh + 0.75);
        }
      }
    }
  }
}

function Panorama(props: { asset: Asset }) {
  const error = signal("");
  const yaw = signal(0);
  const pitch = signal(0);
  const fov = signal(PANO_DEFAULT_FOV);
  const imgSize = signal<{ width: number; height: number } | null>(null);
  const dragging = signal(false);
  let lastX: number | null = null;
  let lastY: number | null = null;
  const src = () => exampleMediaUrl(props.asset) ?? requestExampleThumb(props.asset, "file");
  effect(() => { void props.asset.id; error.set(""); imgSize.set(null); });

  return (
    <View accessibilityLabel="world-panorama" class={`relative min-h-0 w-full flex-1 overflow-hidden ${round("card")}`}>
      {src() ? (
        <>
          <Image accessibilityLabel={`world-panorama-image ${props.asset.id}`} src={src()!} style={{ position: "absolute", width: 1, height: 1, opacity: 0.01 }} onLoad={(e) => imgSize.set(e.size)} onError={(e) => error.set(e.message)} />
          <Canvas
            accessibilityLabel="world-panorama-canvas" class="h-full w-full" style={{ cursor: dragging() ? "grabbing" : "grab" }}
            onStartShouldSetResponder={() => true} onMoveShouldSetResponder={() => true} onResponderTerminationRequest={() => false}
            onResponderGrant={(e) => { dragging.set(true); lastX = e.pageX; lastY = e.pageY; }}
            onResponderMove={(e) => {
              if (lastX === null || lastY === null) { lastX = e.pageX; lastY = e.pageY; return; }
              yaw.set(((yaw() - (e.pageX - lastX) * 0.008) % TWO_PI + TWO_PI) % TWO_PI);
              pitch.set(clampNumber(pitch() + (e.pageY - lastY) * 0.006, -1.25, 1.25));
              lastX = e.pageX; lastY = e.pageY;
            }}
            onResponderRelease={() => { dragging.set(false); lastX = null; lastY = null; }}
            onResponderTerminate={() => { dragging.set(false); lastX = null; lastY = null; }}
            onWheel={(e) => fov.set(clampNumber(fov() + (e.deltaMode === "lines" ? e.delta.y * 16 : e.delta.y) * 0.002, PANO_MIN_FOV, PANO_MAX_FOV))}
            draw={(cx, size) => { const s = src(); if (s) drawPanorama(cx, size, s, imgSize()?.width || 512, imgSize()?.height || 256, yaw(), pitch(), fov()); }}
          />
          <ActionToolbar accessibilityLabel="panorama-controls" class={`absolute bottom-2 end-2 flex-row items-center gap-1 border border-border/80 bg-card/90 px-1.5 py-1 ${round("control")}`}>
            <IconButton icon="ChevronLeft" label="panorama-left" hint={t("motores.rotate")} size={13} onPress={() => yaw.set(((yaw() - 0.35) % TWO_PI + TWO_PI) % TWO_PI)} />
            <IconButton icon="ChevronRight" label="panorama-right" hint={t("motores.rotate")} size={13} onPress={() => yaw.set((yaw() + 0.35) % TWO_PI)} />
            <ActionToolbarSeparator />
            <IconButton icon="Minus" label="panorama-zoom-out" hint={`${t("examples.section.world")} −`} size={13} disabled={fov() >= PANO_MAX_FOV - 0.01} onPress={() => fov.set(clampNumber(fov() + 0.2, PANO_MIN_FOV, PANO_MAX_FOV))} />
            <IconButton icon="Plus" label="panorama-zoom-in" hint={`${t("examples.section.world")} +`} size={13} disabled={fov() <= PANO_MIN_FOV + 0.01} onPress={() => fov.set(clampNumber(fov() - 0.2, PANO_MIN_FOV, PANO_MAX_FOV))} />
            <ActionToolbarSeparator />
            <IconButton icon="RotateCcw" label="panorama-reset" hint={t("model.reset")} size={13} onPress={() => { yaw.set(0); pitch.set(0); fov.set(PANO_DEFAULT_FOV); }} />
            <Tip tip={<HintBox text={t("examples.section.worldHint")} />}><View class="px-1" accessibilityLabel="panorama-hint"><Glyph name="Info" size={12} color="muted-foreground" /></View></Tip>
          </ActionToolbar>
        </>
      ) : (
        <View accessibilityLabel={`tile ${props.asset.id}`} class="h-full w-full items-center justify-center"><Glyph name="Images" size={48} color="muted-foreground" /></View>
      )}
      {error() ? <Text class="absolute top-2 start-2 text-xs text-destructive">{error()}</Text> : null}
    </View>
  );
}

function WorldMedia(props: { asset: Asset }) {
  const mode = signal<"video" | "mesh" | "panorama">(snapshot().dev?.worldMode ?? "video");
  const source = () => snapshot().assets.find((a) => a.id === props.asset.source);
  return (
    <View class="h-full w-full flex-1 gap-2" accessibilityLabel="world-detail">
      <View accessibilityLabel="world-tabs" class="flex-row items-center gap-1 border-b border-border/70 pb-1.5">
        <SegmentedTabs value={mode()} options={[{ value: "video", label: t("examples.worldVideo") }, { value: "mesh", label: t("examples.worldMesh") }, { value: "panorama", label: t("ux.v2.studio.examplePanorama") }]} onChange={(v) => mode.set(v as "video" | "mesh" | "panorama")} />
      </View>
      {mode() === "video" ? <VideoPlayback asset={() => props.asset} world /> : mode() === "mesh" ? <ModelViewer asset={props.asset} world /> : source() ? <Panorama asset={source()!} /> : <Text accessibilityLabel="world-panorama-missing">—</Text>}
    </View>
  );
}

const BLANK: Asset = { id: "", section: "", group: "", title: "", prompt: "", kind: "", file: "", model: null, status: "", workflow: "" };

function Detail() {
  const asset = () => selectedAsset() ?? BLANK;
  const horizontal = () => windowSize().width >= 680;
  const handleClose = () => { copiedPrompt.set(false); closeAsset(); };
  const kind = () => asset().kind;

  return (
    <DialogShell open={selectedAsset() !== null} testID="explore-detail" label="explore-detail" width={Math.min(windowSize().width - 48, 1080)} fillHeight card={`flex-col overflow-hidden border border-border bg-card text-card-foreground ${round("surface")}`} backdropOpacity={0.7} activeWhen={() => selectedAsset() !== null} onClose={handleClose}>
      <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-3 border-b border-border/80 px-5 py-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <Text class="line-clamp-1 min-w-0 text-base font-semibold text-foreground" accessibilityLabel="explore-detail-title">{asset().title}</Text>
          <Badge text={asset().kind.toUpperCase()} tone="info" />
        </View>
        <ActionToolbar accessibilityLabel="explore-detail-actions">
          <ActionToolbarGroup>
            <ActionButton icon={copiedPrompt() ? "Check" : "Copy"} label={t("notes.copy")} accessibilityLabel="explore-copy-prompt" hint={t("examples.prompt")} small disabled={!asset().prompt.trim()} onPress={() => void copyPromptText(asset().prompt)} />
            <ActionButton icon="Wand2" label={t("asset.generatorOpen")} accessibilityLabel="explore-open-generator" primary small onPress={() => openAssetInGenerator(asset())} />
          </ActionToolbarGroup>
          <ActionToolbarSeparator />
          <IconButton icon="X" label="explore-close" hint={t("common.close", "closeAction")} onPress={handleClose} />
        </ActionToolbar>
      </View>
      <ResizablePanelGroup axis={horizontal() ? "horizontal" : "vertical"} class="min-h-0 w-full min-w-0 flex-1" handleClass={horizontal() ? "w-px bg-border/80 hover:bg-primary/60" : "h-px bg-border/80 hover:bg-primary/60"} handleAccessibilityLabel={t("ux.v2.studio.inspector")}>
        <ResizablePanel minSize={280} class="min-h-0 min-w-0 overflow-hidden">
          <View class="h-full min-h-64 w-full flex-1 items-center justify-center bg-muted/30 p-4" accessibilityLabel="explore-detail-media">
            {asset().section === "world" && kind() === "video" ? <WorldMedia asset={asset()} /> : kind() === "model" ? <ModelViewer asset={asset()} /> : kind() === "video" ? <VideoPlayback asset={asset} /> : kind() === "gif" ? <Picture asset={asset} glyph={48} fit="contain" label="gif" which={reduceMotion() ? "thumb" : "file"} /> : kind() === "audio" ? <AudioMedia asset={asset} /> : <Picture asset={asset} glyph={48} fit="contain" label="detail" which="file" />}
          </View>
        </ResizablePanel>
        <ResizablePanel size={360} minSize={260} maxSize={520} class="min-h-0 min-w-0 overflow-hidden bg-background/40">
          <Scroll class="h-full min-h-0 w-full flex-1" contentClass="min-w-0 w-full p-4" accessibilityLabel="explore-detail-meta">
            <SimpleTable
              label={t("ux.v2.studio.inspector")}
              columns={[{ label: t("ux.v2.studio.inspector"), class: "w-24" }, { label: t("asset.result") }]}
              rows={[
                [t("examples.section"), `${sectionLabel(asset().section)} · ${groupLabel(asset().group)}`],
                [t("builder.status"), asset().status],
                [t("integrations.local.model"), asset().model ?? ""],
                [t("examples.workflow"), asset().workflow],
                [t("main.target.file"), <Text class="font-mono text-xs text-foreground">{asset().file}</Text>],
                [t("examples.prompt"), asset().prompt],
              ]}
            />
          </Scroll>
        </ResizablePanel>
      </ResizablePanelGroup>
    </DialogShell>
  );
}

export function Explore(props?: { embedded?: boolean }) {
  const track = scopedTrack();
  return (
    <View class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background" accessibilityLabel="explore-body">
      <ResizablePanelGroup axis="horizontal" class="h-full min-h-0 w-full min-w-0 flex-1" handleClass="w-px bg-border/80 hover:bg-primary/60" handleThumbClass="h-6 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-60 transition" handleAccessibilityLabel={t("examples.section")}>
        <ResizablePanel size={railWidth()} minSize={180} maxSize={300} fixed onResize={({ size }) => railWidth.set(size)} class="min-h-0 min-w-0 overflow-hidden border-r border-border/70">
          <Rail />
        </ResizablePanel>
        <ResizablePanel minSize={320} class="min-h-0 min-w-0 overflow-hidden">
          <View class="h-full min-h-0 w-full flex-1 flex-col overflow-hidden" accessibilityLabel="explore-main" ref={track("explore:main")}>
            <Header embedded={props?.embedded} />
            <Gallery />
          </View>
        </ResizablePanel>
      </ResizablePanelGroup>
      <Detail />
      {props?.embedded ? null : <CloudAssets />}
    </View>
  );
}
