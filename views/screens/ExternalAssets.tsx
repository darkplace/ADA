import { Clipboard, Scroll, Text, View, host, openUrl, signal, windowSize } from "nsh";
import { Button, DataTable, HoverCard, Select, type DataTableCell, type DataTableHeaderCell, type DataTableSort } from "nsh/base";
import { EXTERNAL_ASSETS, type ExternalAsset, type ExternalAssetKind } from "../external-assets";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { mediaOpBusy, uploadMedia } from "../library";
import { selectedProject as currentProject, snapshot, t } from "../store";
import { SearchField, SegmentedChoice, SelectTrigger } from "../ui/inputs";
import { ActionButton, DISABLED, FOCUS, HintBox, IconButton, round, scopedTrack, Tip } from "../ui/kit";
import { Drawer } from "../ui/overlays";
import { Badge, EmptyState } from "../ui/surfaces";

export const cloudOpen = signal(snapshot().dev?.cloud === true);
const query = signal("");
const kind = signal<ExternalAssetKind | "all">("all");
const license = signal("all");
const view = signal<"table" | "cards">("table");
const sort = signal<DataTableSort | null>(null);
const error = signal(false);
const copiedId = signal<string | null>(null);

export const CLOUD_KINDS: ExternalAssetKind[] = ["world", "kit", "character", "prop", "vfx", "material", "ui", "audio", "reference"];
const LABELS: Record<ExternalAssetKind, string> = {
  world: "3D / World", kit: "3D / Kit", character: "3D / Character", prop: "3D / Prop",
  vfx: "VFX", material: "Material", ui: "UI", audio: "Audio", reference: "Reference",
};
const LICENSES = [...new Set(EXTERNAL_ASSETS.map((a) => a.license))].sort((a, b) => a.localeCompare(b));
const POPUP = `max-h-64 min-w-48 border border-border/80 bg-popover p-1 shadow-md ${round("control")}`;
const ITEM = `flex-row items-center px-2 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-accent ${round("control")}`;

let shellOpenHooked = false;
function ensureShellOpenListener(): void {
  if (shellOpenHooked) return;
  shellOpenHooked = true;
  host.on<{ ok?: boolean }>("ada.shell.opened", (ev) => {
    if (ev && ev.ok === false) error.set(true);
  });
}

export function filterCloud(search: string, selected: ExternalAssetKind | "all" = "all", chosenLicense = "all") {
  const q = search.trim().toLowerCase();
  return EXTERNAL_ASSETS.filter(
    (a) => (selected === "all" || a.kind === selected) && (chosenLicense === "all" || a.license === chosenLicense) &&
      `${a.title} ${a.source} ${a.license} ${a.tags.join(" ")}`.toLowerCase().includes(q),
  );
}
export const cloudCount = (selected: ExternalAssetKind | "all") => EXTERNAL_ASSETS.filter((a) => selected === "all" || a.kind === selected).length;

export async function openCloudSource(url: string) {
  ensureShellOpenListener();
  error.set(false);
  try {
    host.post("ada.shell.openUrl", { url });
    return;
  } catch {
    try { error.set(!(await openUrl(url)).opened); } catch { error.set(true); }
  }
}

async function copyCloudUrl(asset: ExternalAsset): Promise<void> {
  try {
    await Clipboard.writeText(asset.url);
    copiedId.set(asset.id);
    setTimeout(() => { if (copiedId() === asset.id) copiedId.set(null); }, 1800);
  } catch {
    error.set(true);
  }
}

function sortedAssets(rows: ExternalAsset[], by: DataTableSort | null): ExternalAsset[] {
  if (!by) return rows;
  const text = (a: ExternalAsset) => (by.key === "kind" ? LABELS[a.kind] : String(a[by.key as "title" | "source" | "license"] ?? ""));
  const sign = by.direction === "descending" ? -1 : 1;
  return [...rows].sort((a, b) => sign * text(a).localeCompare(text(b)));
}

function CloudTable(props: { rows: ExternalAsset[] }) {
  const track = scopedTrack();
  return (
    <DataTable
      accessibilityLabel="cloud-table"
      class="min-h-0 w-full flex-1"
      columns={[
        { key: "title", title: t("np.name"), grow: 2, minWidth: 180, sortable: true },
        { key: "source", title: t("examples.source"), grow: 1, minWidth: 110, sortable: true },
        { key: "kind", title: t("examples.section"), width: 152, sortable: true },
        { key: "license", title: t("examples.cloudLicense"), grow: 1, minWidth: 160, sortable: true },
        { key: "open", title: t("common.open"), width: 160, align: "end", sortable: false },
      ]}
      data={props.rows.map((a) => ({ title: a.title, source: a.source, kind: LABELS[a.kind], license: a.license, open: "" }))}
      sort={sort()}
      onSortChange={(e) => sort.set(e.sort)}
      rowHeight={38}
      headerHeight={30}
      rowHeader={false}
      rowSelectable={false}
      columnSelectable={false}
      resizableColumns={false}
      movableColumns={false}
      stripe
      horizontalScrollbar
      classes={{ root: `overflow-hidden border border-border/60 bg-background/40 ${round("card")}`, header: "border-b border-border/60 bg-muted/30", headerCell: "px-2.5", row: "border-b border-border/50 hover:bg-accent/40", rowOdd: "bg-muted/15", cell: "px-2.5 justify-center" }}
      renderHeaderCell={(cell: DataTableHeaderCell) => (
        <View ref={track(`cloud:header:${cell.key}`)} class={`w-full flex-row items-center gap-1 ${cell.key === "open" ? "justify-end" : "justify-start"}`}>
          <Text ref={track(`cloud:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
          {cell.sort ? <Glyph name={cell.sort === "ascending" ? "ChevronUp" : "ChevronDown"} size={GLYPH_SIZE.badge} tone="primary" /> : null}
        </View>
      )}
      renderCell={(cell: DataTableCell) => {
        const asset = props.rows[cell.row];
        if (!asset) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
        if (cell.key === "open") {
          return (
            <View class="w-full flex-row items-center justify-end gap-1">
              <Tip text={asset.url}>
                <ActionButton
                  small
                  icon="ExternalLink"
                  label={t("examples.cloudOpen")}
                  accessibilityLabel={`cloud-asset ${asset.id}`}
                  onPress={() => void openCloudSource(asset.url)}
                />
              </Tip>
              <IconButton
                icon={copiedId() === asset.id ? "Check" : "Copy"}
                label={`cloud-copy ${asset.id}`}
                hint={t("notes.copy")}
                color={copiedId() === asset.id ? "primary" : "muted-foreground"}
                size={13}
                onPress={() => void copyCloudUrl(asset)}
              />
            </View>
          );
        }
        if (cell.key === "kind") {
          return (
            <View ref={track(`cloud:${cell.row}:kind`)} class="w-full min-w-0 flex-row items-center justify-center">
              <Badge text={cell.text} measure={track(`cloud:${cell.row}:kind-badge`)} />
            </View>
          );
        }
        if (cell.key === "license") {
          return (
            <View ref={track(`cloud:${cell.row}:license`)} class="w-full min-w-0 flex-row items-center gap-1.5">
              <Text class="line-clamp-1 min-w-0 shrink text-xs text-muted-foreground">{cell.text}</Text>
              {asset.reference ? <Badge text={t("examples.cloudReference")} tone="warn" measure={track(`cloud:${cell.row}:license-badge`)} /> : null}
            </View>
          );
        }
        if (cell.key === "title") {
          return (
            <HoverCard openDelay={350} closeDelay={180} placement="bottom" align="start" popupClass={`w-72 border border-border bg-popover p-3 shadow-md ${round("card")}`} trigger={<View focusable tooltip={<HintBox text={`${asset.title} · ${asset.source} · ${asset.tags.join(" · ")}`} wide />} accessibilityLabel={cell.text} class={`w-full min-w-0 ${FOCUS} ${round("control")}`}><Text class="line-clamp-1 w-full text-xs font-medium text-foreground">{cell.text}</Text></View>}>
              <View class="gap-1">
                <Text class="text-xs font-semibold text-popover-foreground">{asset.title}</Text>
                <Text class="text-xs text-muted-foreground">{asset.source}</Text>
                <Text class="text-xs text-muted-foreground">{asset.tags.join(" · ")}</Text>
              </View>
            </HoverCard>
          );
        }
        return <Text class="line-clamp-1 w-full text-xs text-muted-foreground">{cell.text}</Text>;
      }}
    />
  );
}

export function CloudAssets() {
  const rows = () => sortedAssets(filterCloud(query(), kind(), license()), sort());
  const reset = () => { query.set(""); kind.set("all"); license.set("all"); };
  const kindItems = () => [
    { value: "all", title: `${t("examples.cloudAll")} (${cloudCount("all")})` },
    ...CLOUD_KINDS.map((k) => ({ value: k, title: `${LABELS[k]} (${cloudCount(k)})` })),
  ];
  const licenseItems = () => [{ value: "all", title: t("examples.cloudAll") }, ...LICENSES.map((v) => ({ value: v, title: v }))];

  return (
    <Drawer
      open={cloudOpen()}
      testID="cloud-dialog"
      title={t("ux.v2.studio.cloudLibraries")}
      titleAccessibilityLabel="cloud-dialog"
      closeLabel="cloud-close"
      closeHint={t("common.close", "closeAction")}
      width={Math.min(940, Math.max(440, windowSize().width - 64))}
      onClose={() => cloudOpen.set(false)}
    >
      <View class="min-h-0 flex-1 gap-3.5">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{t("ux.rebuild.cloudSubtitle")}</Text>
          <ActionButton
            small
            primary
            icon="Upload"
            label={t("builder.mediaAdd")}
            accessibilityLabel="cloud-import-media"
            hint={currentProject() === null ? t("builder.noProject") : t("builder.mediaAdd")}
            disabled={currentProject() === null || mediaOpBusy()}
            onPress={() => { const pid = currentProject()?.id; if (pid) uploadMedia(pid, true); }}
          />
        </View>

        <View class="flex-row flex-wrap items-center gap-2">
          <SearchField label="cloud-search" value={query()} onChange={(v) => query.set(v)} placeholder={t("examples.cloudSearch")} class="min-w-44 flex-1" />
          <Select
            accessibilityLabel="cloud-kinds"
            value={kind()}
            items={kindItems()}
            onChange={(e) => { if (e.value !== null) kind.set(e.value as ExternalAssetKind | "all"); }}
            popupClass={POPUP}
            itemClass={ITEM}
            trigger={
              <SelectTrigger compact class="w-44" value={kind() === "all" ? t("examples.cloudAll") : LABELS[kind() as ExternalAssetKind]} />
            }
          />
          <Select
            accessibilityLabel="cloud-license"
            value={license()}
            items={licenseItems()}
            onChange={(e) => { if (e.value !== null) license.set(e.value); }}
            popupClass={POPUP}
            itemClass={ITEM}
            trigger={
              <SelectTrigger compact class="w-36" value={license() === "all" ? t("examples.cloudLicense") : license()} />
            }
          />
          <View accessibilityLabel="cloud-view-switch">
            <SegmentedChoice small field="cloud-view" value={view()} options={[{ value: "table", label: t("ux.rebuild.viewTable") }, { value: "cards", label: t("ux.rebuild.viewCards") }]} onChange={(v) => view.set(v as "table" | "cards")} />
          </View>
        </View>

        {error() ? <Text accessibilityLabel="cloud-open-error" class="text-xs text-destructive">{t("work.error")}</Text> : null}

        <View accessibilityLabel="cloud-catalogue" class="min-h-0 flex-1">
          {rows().length === 0 ? (
            <EmptyState icon="Cloud" text={t("examples.cloudEmpty")} label="cloud-empty" action={{ label: t("trace.clear"), icon: "RotateCcw", onPress: reset, accessibilityLabel: "cloud-reset" }} />
          ) : view() === "table" ? (
            <CloudTable rows={rows()} />
          ) : (
            <Scroll accessibilityLabel="cloud-cards" class="min-h-0 flex-1" contentClass="grid grid-cols-2 gap-2.5 py-1">
              {rows().map((asset) => (
                <View class={`gap-2 border border-border/60 bg-background/40 p-3.5 ${round("card")}`}>
                  <View class="flex-row items-start justify-between gap-2">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="line-clamp-1 text-xs font-medium text-foreground">{asset.title}</Text>
                      <Text class="text-xs text-muted-foreground">{asset.source}</Text>
                    </View>
                    <Badge text={LABELS[asset.kind]} />
                  </View>
                  <View class="flex-row items-center justify-between gap-2 border-t border-border/50 pt-2">
                    <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{asset.license}</Text>
                    <View class="flex-row items-center gap-1">
                      <IconButton icon={copiedId() === asset.id ? "Check" : "Copy"} label={`cloud-copy ${asset.id}`} hint={t("notes.copy")} color={copiedId() === asset.id ? "primary" : "muted-foreground"} size={13} onPress={() => void copyCloudUrl(asset)} />
                      <ActionButton small icon="ExternalLink" label={t("examples.cloudOpen")} accessibilityLabel={`cloud-asset ${asset.id}`} onPress={() => void openCloudSource(asset.url)} />
                    </View>
                  </View>
                </View>
              ))}
            </Scroll>
          )}
        </View>
      </View>
    </Drawer>
  );
}
