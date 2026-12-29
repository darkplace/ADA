import { token, Clipboard, Text, View, effect, signal, untracked } from "nsh";
import { Button, Editor, Input, Tree, type TreeEntry, type TreeItem } from "nsh/base";
import { currentProject } from "../../chat";
import { failureFor, fsFailure, openPath, revealPath } from "../../fsopen";
import { fmtBytes, fmtDate } from "../../format";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import { onPanelLeave, panelCall } from "../../panels";
import { openTaskView, snapshot, t } from "../../store";
import { appKind, currentPhase, phaseTitle, pipelineProject } from "../../pipeline";
import { NoContext } from "./parts";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, IconButton, Tip, fullTip, round } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner } from "../../ui/surfaces";

const workProject = () => appKind(pipelineProject()) === null ? currentProject() : pipelineProject();
const phase = () => currentPhase(workProject()?.pipeline);

interface Entry {
  name: string;
  path: string;
  kind: "file" | "directory" | "symlink";
  link: boolean;
  blocked: boolean;
  size: number;
  modifiedAt: number;
  hidden: boolean;
}

interface Listing {
  path: string;
  entries: Entry[];
  truncated: boolean;
}

interface Preview {
  path: string;
  name: string;
  size: number;
  text: string;
}

type Mode = "mkdir" | "rename" | "remove" | null;

/** Placeholder ids (a folder not read yet, an empty folder) hold `//`, which no entry path can. */
const MARK = "//";

/** A canonical project-relative path: `/` separators, no leading/trailing slash, no `.` or `..`. */
function relativePath(raw: string): string {
  const parts: string[] = [];
  for (const part of raw.replace(/\\/g, "/").split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      parts.pop();
      continue;
    }
    parts.push(part);
  }
  return parts.join("/");
}

/** The folders listed so far, by path relative to the project folder (`""` is the folder itself). */
const listings = signal<Record<string, Listing>>({});
const entries = signal<Record<string, Entry>>({});
/** The folder the breadcrumb is in: the tree shows its entries. */
const cwd = signal("");
const expanded = signal<string[]>([]);
const selected = signal<string | null>(null);
const preview = signal<Preview | null>(null);
const previewError = signal<string | null>(null);
const showHidden = signal(false);
const query = signal("");
const loading = signal(false);
const failure = signal<string | null>(null);
const mode = signal<Mode>(null);
const draft = signal("");
/** What the last Copy path did, shown for a moment (the legacy "Copied"). */
const notice = signal<string | null>(null);
/** Bumped on navigation/reload so a listing or read answered late cannot revive stale ids. */
let generation = 0;

let loadedFor: string | null = null;

function clear(): void {
  generation += 1;
  listings.set({});
  entries.set({});
  cwd.set("");
  expanded.set([]);
  selected.set(null);
  preview.set(null);
  previewError.set(null);
  mode.set(null);
  failure.set(null);
  if (fsFailure()?.area === "work") fsFailure.set(null);
}

/** Pinned panels keep all of this; an unpinned one forgets the view (not the files). */
onPanelLeave("work", () => {
  query.set("");
  showHidden.set(false);
  clear();
  loadedFor = null;
});

async function load(rawPath: string, epoch = generation): Promise<Listing | null> {
  const path = relativePath(rawPath);
  const project = workProject();
  if (project === null) return null;
  try {
    const listing = await panelCall<Listing>("work", "list", { projectId: project.id, path });
    if (epoch !== generation) return null;
    const canonical: Listing = {
      path,
      entries: listing.entries.map((entry) => ({ ...entry, path: relativePath(entry.path) })),
      truncated: listing.truncated,
    };
    listings.set({ ...listings(), [path]: canonical });
    const known = { ...entries() };
    for (const entry of canonical.entries) known[entry.path] = entry;
    entries.set(known);
    return canonical;
  } catch (error) {
    if (epoch === generation) failure.set(error instanceof Error ? error.message : String(error));
    return null;
  }
}

async function reloadAll(): Promise<void> {
  const project = workProject();
  if (project === null) return;
  generation += 1;
  const epoch = generation;
  loading.set(true);
  const keep = [...new Set([cwd(), ...expanded()].map(relativePath))];
  listings.set({});
  entries.set({});
  failure.set(null);
  for (const path of keep) {
    if (epoch !== generation) return;
    await load(path, epoch);
  }
  if (epoch !== generation) return;
  expanded.set(expanded().map(relativePath).filter((path) => listings()[path] !== undefined));
  const current = selected();
  if (current !== null && entries()[relativePath(current)] === undefined) {
    selected.set(null);
    preview.set(null);
    previewError.set(null);
    mode.set(null);
  }
  loading.set(false);
}

async function enter(rawPath: string): Promise<void> {
  const project = workProject();
  if (project === null) return;
  const target = relativePath(rawPath);
  const current = cwd();
  // Canonical ids only: the root, a breadcrumb/Up ancestor, or a directory of the loaded listing.
  const ancestor = target === "" || target === current || current.startsWith(`${target}/`);
  if (!ancestor) {
    const entry = entries()[target];
    if (entry === undefined || entry.kind !== "directory" || entry.blocked) return;
  }
  generation += 1;
  const epoch = generation;
  cwd.set(target);
  expanded.set([]);
  selected.set(null);
  preview.set(null);
  previewError.set(null);
  mode.set(null);
  listings.set({});
  entries.set({});
  loading.set(true);
  failure.set(null);
  await load(target, epoch);
  if (epoch === generation) loading.set(false);
}

async function expand(rawPath: string): Promise<void> {
  const path = relativePath(rawPath);
  if (listings()[path] === undefined) await load(path);
}

async function select(rawId: string): Promise<void> {
  const id = relativePath(rawId);
  const entry = entries()[id];
  if (entry === undefined) {
    selected.set(null);
    mode.set(null);
    preview.set(null);
    previewError.set(null);
    return;
  }
  selected.set(id);
  mode.set(null);
  preview.set(null);
  previewError.set(null);
  if (entry.kind !== "file" || entry.blocked) return;
  const project = workProject();
  if (project === null) return;
  const epoch = generation;
  try {
    const read = await panelCall<Preview>("work", "read", { projectId: project.id, path: id });
    if (epoch === generation && selected() === id) preview.set(read);
  } catch (error) {
    if (epoch === generation && selected() === id) previewError.set(error instanceof Error ? error.message : String(error));
  }
}

function parentOf(path: string): string {
  const cut = path.lastIndexOf("/");
  return cut < 0 ? "" : path.slice(0, cut);
}

async function run(op: "mkdir" | "rename" | "remove", args: Record<string, unknown>): Promise<boolean> {
  const project = workProject();
  if (project === null) return false;
  const path = typeof args.path === "string" ? relativePath(args.path) : "";
  args = { ...args, path };
  try {
    if (op === "remove") {
      const confirmation = await panelCall<{ token?: string } | null>("work", "confirmRemove", { projectId: project.id, path });
      if (typeof confirmation?.token !== "string" || confirmation.token.length === 0) {
        throw new Error("confirmRemove: missing confirmation token");
      }
      args = { ...args, token: confirmation.token };
    }
    await panelCall("work", op, { projectId: project.id, ...args });
    failure.set(null);
    return true;
  } catch (error) {
    failure.set(error instanceof Error ? error.message : String(error));
    return false;
  }
}

async function createFolder(): Promise<void> {
  const name = draft().trim();
  if (name === "") return;
  if (await run("mkdir", { path: cwd(), name })) {
    mode.set(null);
    draft.set("");
    await reloadAll();
  }
}

async function renameSelected(): Promise<void> {
  const id = selected();
  const name = draft().trim();
  if (id === null || name === "") return;
  if (await run("rename", { path: id, name })) {
    mode.set(null);
    draft.set("");
    selected.set(null);
    preview.set(null);
    await reloadAll();
  }
}

async function removeSelected(): Promise<void> {
  const id = selected();
  if (id === null) return;
  if (await run("remove", { path: id, confirm: true })) {
    mode.set(null);
    selected.set(null);
    preview.set(null);
    expanded.set(expanded().filter((path) => path !== id && !path.startsWith(`${id}/`)));
    await reloadAll();
  }
}

/** Copy path puts the entry's path inside the project folder on the system clipboard. */
async function copyPath(): Promise<void> {
  const id = selected();
  if (id === null) return;
  try {
    await Clipboard.writeText(id);
    notice.set(t("work.copied"));
    setTimeout(() => notice.set(null), 1800);
  } catch (error) {
    failure.set(error instanceof Error ? error.message : String(error));
  }
}

function visible(entry: Entry): boolean {
  return showHidden() || !entry.hidden;
}

function matches(entry: Entry): boolean {
  const needle = query().trim().toLowerCase();
  return needle === "" || entry.name.toLowerCase().includes(needle);
}

function items(rawPath: string, all = false): TreeItem[] {
  const path = relativePath(rawPath);
  const listing = listings()[path];
  if (listing === undefined) return [];
  const out: TreeItem[] = [];
  for (const entry of listing.entries) {
    if (!visible(entry)) continue;
    const id = relativePath(entry.path);
    if (entry.kind === "directory" && !entry.blocked) {
      const loaded = listings()[id] !== undefined;
      // A folder whose name matches shows what it holds; otherwise only the matches inside it count.
      const kids = loaded ? items(id, matches(entry)) : [];
      if (query().trim() !== "" && !all && !matches(entry) && kids.length === 0) continue;
      const children = loaded ? kids : [{ id: `${id}${MARK}loading`, label: "…", disabled: true }];
      out.push({
        id,
        label: entry.name,
        children: children.length === 0 ? [{ id: `${id}${MARK}empty`, label: "—", disabled: true }] : children,
      });
    } else if (all || matches(entry)) {
      out.push({ id, label: entry.name, disabled: entry.blocked });
    }
  }
  return out;
}

/** The first entry the search shows, in tree order, looking into the folders already read. */
function firstMatch(path: string): Entry | null {
  for (const entry of listings()[path]?.entries ?? []) {
    if (!visible(entry)) continue;
    if (matches(entry)) return entry;
    if (entry.kind === "directory" && !entry.blocked) {
      const inside = firstMatch(entry.path);
      if (inside !== null) return inside;
    }
  }
  return null;
}

/** Enter in the search box: a file is selected (and previewed), a folder is opened in the tree. */
async function openFirstMatch(): Promise<void> {
  const entry = firstMatch(cwd());
  if (entry === null || entry.blocked) return;
  if (entry.kind === "directory") {
    if (expanded().includes(entry.path)) {
      // Already open: Enter again goes into it and picks its first file.
      const file = listings()[entry.path]?.entries.find((child) => child.kind === "file" && visible(child));
      if (file !== undefined) await select(file.path);
      return;
    }
    expanded.set([...expanded(), entry.path]);
    await expand(entry.path);
  } else {
    await select(entry.path);
  }
}

const EXTENSIONS: [string[], IconName, GlyphTone][] = [
  [["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "tif", "tiff"], "FileImage", "violet"],
  [["mp4", "mkv", "webm", "mov", "avi", "wmv", "flv"], "FileVideo", "violet"],
  [["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"], "FileAudio", "violet"],
  [["zip", "tar", "gz", "xz", "7z", "rar", "bz2", "zst"], "FileArchive", "warning"],
  [["c", "h", "cc", "cpp", "hpp", "py", "rs", "js", "jsx", "ts", "tsx", "go", "java", "kt", "lua", "sh", "json", "yml", "yaml", "toml", "xml", "html", "css", "scss", "sql", "diff", "patch", "md"], "FileCode2", "primary"],
  [["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "rtf", "epub"], "FileText", "primary"],
];

/** The glyph and tone the legacy gives an entry: folders and archives warm, media violet, code and documents primary. */
function markOf(entry: Entry | undefined): { icon: IconName; tone: GlyphTone } {
  if (entry === undefined) return { icon: "File", tone: "neutral" };
  if (entry.kind === "directory") return { icon: "Folder", tone: "warning" };
  if (entry.kind === "symlink" || entry.link) return { icon: "Link2", tone: "violet" };
  const ext = languageOf(entry.name)?.toLowerCase() ?? "";
  const found = EXTENSIONS.find(([names]) => names.includes(ext));
  return found === undefined ? { icon: "File", tone: "neutral" } : { icon: found[1], tone: found[2] };
}

function Row(props: { row: TreeEntry }) {
  const entry = () => entries()[props.row.id];
  const kindText = () =>
    entry()?.kind === "directory" ? t("work.folder") : entry()?.kind === "symlink" || entry()?.link === true ? t("work.link") : fmtBytes(entry()?.size ?? 0);
  return (
    <View
      class="flex-row items-center gap-2 border-b border-border/40 px-1 py-1.5"
      style={{ paddingLeft: 6 + props.row.depth * 14 }}
      accessibilityLabel={`work-entry ${props.row.label}`}
    >
      {props.row.id.includes(MARK) ? (
        <Text class="text-xs text-muted-foreground">{props.row.label}</Text>
      ) : (
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <View class="size-5 shrink-0 items-center justify-center">
            {entry()?.blocked === true ? (
              <Glyph name={markOf(entry()).icon} size={GLYPH_SIZE.nav} color="destructive" />
            ) : (
              <Glyph name={markOf(entry()).icon} size={GLYPH_SIZE.nav} tone={markOf(entry()).tone} />
            )}
          </View>
          <View class="min-w-0 flex-1">
            <Text class={entry()?.blocked === true ? "line-clamp-1 text-xs font-medium text-muted-foreground" : "line-clamp-1 text-xs font-medium text-foreground"}>
              {props.row.label}
            </Text>
            {entry() === undefined || entry()?.blocked === true ? null : (
              <View class="flex-row items-center gap-1">
                <Text class="text-xs text-muted-foreground">{kindText()}</Text>
                <Text class="text-xs text-muted-foreground">·</Text>
                <Text class="text-xs text-muted-foreground" accessibilityLabel={`work-date ${props.row.label}`}>
                  {fmtDate(entry()?.modifiedAt ?? 0).slice(0, 10)}
                </Text>
              </View>
            )}
          </View>
          {entry()?.blocked === true ? <Badge text={t("work.error").split(":")[0] ?? ""} tone="bad" icon="Lock" /> : null}
        </View>
      )}
    </View>
  );
}

function languageOf(name: string): string | null {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1) : null;
}

function Breadcrumb() {
  const parts = () => cwd().split("/").filter((part) => part !== "");
  return (
      <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-0.5" accessibilityLabel="work-breadcrumb">
      <Tip tip={fullTip(workProject()?.name ?? t("panel.work"))} class="min-w-0">
        <Button accessibilityLabel="crumb-root" onPress={() => void enter("")} class={`min-w-0 max-w-40 px-1 py-0.5 hover:bg-accent ${FOCUS} ${DISABLED} ${round("chip")}`}>
          <Text class="line-clamp-1 min-w-0 truncate text-xs font-medium text-foreground">{workProject()?.name ?? t("panel.work")}</Text>
        </Button>
      </Tip>
      {parts().map((part, index) => (
        <View class="min-w-0 flex-row items-center gap-0.5">
          <Glyph name="ChevronRight" size={GLYPH_SIZE.mark} tone="neutral" />
          <Button
            accessibilityLabel={`crumb ${part}`}
            onPress={() => void enter(parts().slice(0, index + 1).join("/"))}
            class={`min-w-0 max-w-40 px-1 py-0.5 hover:bg-accent ${FOCUS} ${DISABLED} ${round("chip")}`}
          >
            <Text class="line-clamp-1 min-w-0 truncate text-xs text-foreground">{part}</Text>
          </Button>
        </View>
      ))}
    </View>
  );
}

/** The selected entry's name and its actions, in the header block as the legacy has them. */
function Actions() {
  const selectedEntry = (): Entry | undefined => entries()[selected() ?? ""];
  const selectedPath = (): string => selectedEntry()?.path ?? "";
  const isDirectory = (): boolean => selectedEntry()?.kind === "directory";
  const blocked = (): boolean => selectedEntry()?.blocked === true;
  const projectId = (): string => workProject()?.id ?? "";
  const canOpen = (): boolean => projectId() !== "" && selectedPath() !== "" && !blocked();
  const openExternal = (): void => {
    if (canOpen()) openPath("work", selectedPath(), projectId());
  };
  const revealExternal = (): void => {
    if (canOpen()) revealPath("work", selectedPath(), projectId());
  };
  return (
    <View class="gap-1.5 border-t border-border/40 pt-1.5" accessibilityLabel="work-actions">
      <View class="flex-row items-center gap-0.5">
        <Text class="line-clamp-1 min-w-0 flex-1 text-xs font-medium text-foreground" accessibilityLabel="work-selected">
          {selectedPath()}
        </Text>
        {isDirectory() && !blocked() ? (
          <IconButton
            icon="FolderOpen"
            label="work-open"
            hint={t("common.openFolder")}
            size={GLYPH_SIZE.section}
            onPress={() => void enter(selectedPath())}
          />
        ) : null}
        <IconButton
          icon="ExternalLink"
          label="work-open-file"
          hint={isDirectory() ? t("common.openFolder") : t("work.open")}
          size={GLYPH_SIZE.section}
          disabled={!canOpen()}
          onPress={openExternal}
        />
        <IconButton
          icon="FileSearch"
          label="work-reveal"
          hint={t("work.reveal")}
          size={GLYPH_SIZE.section}
          disabled={!canOpen()}
          onPress={revealExternal}
        />
        <IconButton icon="Copy" label="work-copy-path" hint={t("work.copyPath")} size={GLYPH_SIZE.section} onPress={() => void copyPath()} />
        <IconButton
          icon="Pencil"
          label="work-rename"
          hint={t("work.rename")}
          size={GLYPH_SIZE.section}
          onPress={() => {
            draft.set(selectedEntry()?.name ?? "");
            mode.set("rename");
          }}
        />
        <IconButton icon="Trash2" label="work-delete" hint={t("work.delete")} size={GLYPH_SIZE.section} color="destructive" onPress={() => mode.set("remove")} />
      </View>
      {mode() === "rename" ? (
        <View class="flex-row items-center gap-1.5">
          <Input
            accessibilityLabel="work-name"
            value={draft()}
            onChange={(event) => draft.set(event.value)}
            placeholder={t("np.name")}
            onSubmit={() => void renameSelected()}
            class={`h-7 min-w-0 flex-1 border border-border/80 bg-input px-2 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
          />
          <IconButton icon="Check" label="work-rename-confirm" hint={t("work.rename")} size={GLYPH_SIZE.section} onPress={() => void renameSelected()} />
          <IconButton icon="X" label="work-cancel" hint={t("common.cancel")} size={GLYPH_SIZE.section} onPress={() => mode.set(null)} />
        </View>
      ) : null}
      {mode() === "remove" ? (
        <View class={`gap-2 border border-destructive p-2 ${round("control")}`} accessibilityLabel="work-remove-confirmation">
          <Text class="text-xs text-destructive">{`${t("work.deleteConfirm")} ${selectedPath()}`}</Text>
          <View class="flex-row gap-2">
            <ActionButton icon="Trash2" label={t("work.deleteConfirm")} accessibilityLabel="work-delete-confirm" destructive onPress={() => void removeSelected()} />
            <ActionButton icon="X" label={t("common.cancel")} accessibilityLabel="work-cancel" onPress={() => mode.set(null)} />
          </View>
        </View>
      ) : null}
    </View>
  );
}

/** The text of the selected file, under the list. */
function FilePreview() {
  return (
    <View class={`min-h-24 gap-2 border border-border/80 bg-card p-2 ${round("card")}`} accessibilityLabel="work-preview">
      {previewError() !== null ? <ErrorBanner label="work-preview-error" text={previewError() ?? ""} compact /> : null}
      {preview() === null ? (
        previewError() === null && entries()[selected() ?? ""]?.kind === "file" ? <Text class="text-xs text-muted-foreground">{t("work.loading")}</Text> : null
      ) : (
        <Editor
          accessibilityLabel="work-preview-text"
          readOnly
          value={preview()?.text ?? ""}
          language={languageOf(preview()?.name ?? "")}
          softWrap
          folding={false}
          indentGuides={false}
          fontSize={11}
          lineHeight={18}
          class={`min-h-24 flex-1 bg-transparent ${round("control")}`}
        />
      )}
    </View>
  );
}

/** The project folder: a lazy tree, breadcrumb and Up, a text preview, and the legacy actions. */
export function Work() {
  effect(() => {
    const project = workProject();
    untracked(() => {
      if (project === null || project.folder === "") return;
      if (loadedFor !== project.id) {
        clear();
        loadedFor = project.id;
        const epoch = generation;
        loading.set(true);
        void load("", epoch).then(() => {
          if (epoch === generation) loading.set(false);
        });
      }
    });
  });
  return (
    <View class="min-h-0 flex-1" accessibilityLabel="panel-body-work">
      {workProject() === null ? (
        <View class="min-h-0 flex-1 p-2.5">
          <NoContext icon="FolderTree" text={t("work.noRoot")} label="work-empty" />
        </View>
      ) : (workProject()?.folder ?? "") === "" ? (
        <View class="min-h-0 flex-1 p-2.5">
          <EmptyState icon="FolderTree" text={t("work.noRoot")} label="work-empty" />
        </View>
      ) : (
        <View class="min-h-0 flex-1">
          <View class="shrink-0 gap-1.5 border-b border-border/60 p-2.5">
            {phase()?.taskId && snapshot().tasks.some((task) => task.id === phase()?.taskId) ? (
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="text-sm font-medium text-foreground">{phaseTitle(phase()!)}</Text>
                <ActionButton label={t("task.open")} icon="MessageSquareText" small onPress={() => openTaskView(phase()!.taskId!)} />
              </View>
            ) : null}
            <ActionToolbar class="min-w-0 flex-row items-center gap-0.5">
              <ActionToolbarGroup class="flex-row items-center gap-0.5">
                <IconButton icon="ArrowUp" label="work-up" hint={t("work.up")} disabled={cwd() === ""} onPress={() => void enter(parentOf(cwd()))} />
                <IconButton icon="RefreshCw" label="work-refresh" hint={t("common.refresh", "refreshAction")} disabled={loading()} onPress={() => void reloadAll()} />
              </ActionToolbarGroup>
              <Breadcrumb />
              <ActionToolbarSeparator />
              <ActionToolbarGroup class="flex-row items-center gap-0.5">
                <IconButton
                  icon="FolderPlus"
                  label="work-new-folder"
                  hint={t("work.newFolder")}
                  onPress={() => {
                    draft.set("");
                    mode.set(mode() === "mkdir" ? null : "mkdir");
                  }}
                />
                <IconButton
                  icon={showHidden() ? "EyeOff" : "Eye"}
                  label="work-hidden"
                  hint={showHidden() ? t("work.hideHidden") : t("work.showHidden")}
                  onPress={() => showHidden.set(!showHidden())}
                />
              </ActionToolbarGroup>
            </ActionToolbar>
            <View class={`flex-row flex-wrap items-center gap-1.5 border border-border/80 bg-input px-2 hover:border-ring/70 ${round("control")}`}>
              <Glyph name="Search" size={GLYPH_SIZE.badge} tone="neutral" />
              <Input
                accessibilityLabel="work-search"
                autoFocus
                onSubmit={() => void openFirstMatch()}
                value={query()}
                onChange={(event) => query.set(event.value)}
                placeholder={t("work.search")}
                class="h-8 min-w-0 flex-1 bg-transparent text-xs text-foreground"
              />
            </View>
            {mode() === "mkdir" ? (
              <View class="flex-row items-center gap-1.5">
                <Glyph name="FolderPlus" size={GLYPH_SIZE.section} tone="warning" />
                <Input
                  accessibilityLabel="work-name"
                  autoFocus
                  value={draft()}
                  onChange={(event) => draft.set(event.value)}
                  placeholder={t("work.folderName")}
                  onSubmit={() => void createFolder()}
                  class={`h-7 min-w-0 flex-1 border border-border/80 bg-input px-2 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
                />
                <IconButton icon="Check" label="work-create" hint={t("work.create")} size={GLYPH_SIZE.section} disabled={draft().trim() === ""} onPress={() => void createFolder()} />
                <IconButton icon="X" label="work-create-cancel" hint={t("common.cancel")} size={GLYPH_SIZE.section} onPress={() => mode.set(null)} />
              </View>
            ) : null}
            {selected() === null ? null : <Actions />}
            {notice() === null ? null : (
              <Text style={{ color: token("success") }} class="text-xs" accessibilityLabel="work-notice">
                {notice() ?? ""}
              </Text>
            )}
          </View>
          <View class="min-h-0 flex-1 gap-2 p-2.5">
            {failure() === null ? null : <ErrorBanner label="work-error" text={failure() ?? ""} compact />}
            {failureFor("work") === null ? null : <ErrorBanner label="work-open-error" text={failureFor("work") ?? ""} compact />}
            {loading() ? (
              <View class="flex-row items-center gap-2">
                <Glyph name="Loader2" size={GLYPH_SIZE.action} tone="neutral" />
                <Text class="text-xs text-muted-foreground">{t("work.loading")}</Text>
              </View>
            ) : null}
            {listings()[cwd()] !== undefined && items(cwd()).length === 0 ? (
              <View class="items-center gap-2 px-6 py-4" accessibilityLabel="work-none">
                <Glyph name="FolderOpen" size={GLYPH_SIZE.empty} tone="neutral" />
                <Text class="max-w-full text-center text-xs text-muted-foreground">
                  {listings()[cwd()]?.entries.length === 0 ? t("work.empty") : t("work.noMatch")}
                </Text>
                {listings()[cwd()]?.entries.length === 0 ? (
                  <ActionButton
                    icon="FolderPlus"
                    label={t("work.newFolder")}
                    accessibilityLabel="work-empty-new-folder"
                    onPress={() => {
                      draft.set("");
                      mode.set("mkdir");
                    }}
                  />
                ) : null}
              </View>
            ) : null}
            {listings()[cwd()]?.truncated === true ? <Text class="text-xs text-muted-foreground">{t("work.truncated")}</Text> : null}
            <Tree
              accessibilityLabel="work-tree"
              class="min-h-24 flex-1"
              items={items(cwd())}
              expanded={expanded()}
              selected={selected()}
              itemClass="selected:bg-accent/70 hover:bg-accent/50"
              renderItem={(row) => <Row row={row} />}
              onExpandedChange={(event) => {
                const next = [...new Set(event.expanded.map(relativePath))].filter(
                  (id) => id !== "" && entries()[id]?.kind === "directory" && !entries()[id]?.blocked,
                );
                expanded.set(next);
                for (const id of next) void expand(id);
              }}
              onSelectedChange={(event) => void select(event.selected)}
              onAction={(event) => {
                const id = relativePath(event.id);
                const entry = entries()[id];
                if (entry?.kind !== "directory" || entry.blocked) return;
                void enter(id);
              }}
            />
            {selected() !== null && entries()[selected() ?? ""]?.kind === "file" ? <FilePreview /> : null}
          </View>
        </View>
      )}
    </View>
  );
}
