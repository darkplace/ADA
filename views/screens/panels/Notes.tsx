import { Clipboard, Scroll, Text, View, cleanup, computed, effect, host, keymap, signal, untracked } from "nsh";
import { Button, Editor, Input, Tab, Tabs, type EditorRef } from "nsh/base";
import { currentProject } from "../../chat";
import { fmtDate } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { onPanelLeave, panelCall, panelState } from "../../panels";
import { t } from "../../store";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, IconButton, round } from "../../ui/kit";
import { ChipGroup } from "../../ui/inputs";
import { Badge, type BadgeToneName, EmptyState } from "../../ui/surfaces";

interface NoteFile {
  name: string;
  updatedAt: number;
  bytes: number;
}

type Status = "saved" | "saving" | "dirty" | "error" | "copied";
type Ext = "md" | "txt";

/** The pause after the last keystroke before a note is written. */
export const AUTOSAVE_MS = 900;

const scopeChoice = signal<"project" | "global">("project");
const notes = signal<NoteFile[]>([]);
const active = signal<string | null>(null);
const baseName = signal("");
const ext = signal<Ext>("md");
const body = signal("");
const status = signal<Status>("saved");
const failure = signal<string | null>(null);
const query = signal("");
const confirmDelete = signal(false);

/** The scope the shell stores the notes under: the open task's project, or `global`. */
const scope = computed(() => (scopeChoice() === "project" && currentProject() !== null ? (currentProject()?.id ?? "global") : "global"));

let loadedScope: string | null = null;
let dirty = false;
let timer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<void> = Promise.resolve();

const fileName = (): string => `${baseName().trim() === "" ? "note" : baseName().trim()}.${ext()}`;
const extOf = (name: string): Ext => (name.toLowerCase().endsWith(".txt") ? "txt" : "md");
const stemOf = (name: string): string => name.replace(/\.(md|txt)$/i, "");

function fail(error: unknown): void {
  failure.set(error instanceof Error ? error.message : String(error));
  status.set("error");
}

async function refresh(): Promise<NoteFile[]> {
  const list = await panelCall<NoteFile[]>("notes", "list", { scope: scope() });
  notes.set(list);
  return list;
}

/** Writes the open note now (a rename writes the new name and removes the old one). */
function save(): Promise<void> {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  saving = saving.then(async () => {
    const current = active();
    if (current === null || !dirty) return;
    const next = fileName();
    if (next !== current && notes().some((note) => note.name === next)) {
      failure.set(next);
      status.set("error");
      return;
    }
    status.set("saving");
    const text = body();
    const at = scope();
    try {
      const written = await panelCall<NoteFile>("notes", "write", { scope: at, name: next, content: text });
      if (written.name !== current) await panelCall("notes", "remove", { scope: at, name: current });
      if (body() === text && fileName() === next) dirty = false;
      active.set(written.name);
      baseName.set(stemOf(written.name));
      ext.set(extOf(written.name));
      failure.set(null);
      status.set(dirty ? "dirty" : "saved");
      await refresh();
    } catch (error) {
      fail(error);
    }
  });
  return saving;
}

function edited(): void {
  dirty = true;
  status.set("dirty");
  if (timer !== null) clearTimeout(timer);
  timer = setTimeout(() => void save(), AUTOSAVE_MS);
}

async function open(name: string): Promise<void> {
  if (name === active()) return;
  if (dirty) await save();
  try {
    const read = await panelCall<{ name: string; text: string }>("notes", "read", { scope: scope(), name });
    active.set(name);
    baseName.set(stemOf(name));
    ext.set(extOf(name));
    body.set(read.text);
    dirty = false;
    failure.set(null);
    status.set("saved");
    confirmDelete.set(false);
  } catch (error) {
    fail(error);
  }
}

function stamp(): string {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}-${pad(now.getHours())}-${pad(now.getMinutes())}`;
}

export async function createNote(): Promise<void> {
  if (dirty) await save();
  let candidate = `note-${stamp()}.${ext()}`;
  for (let n = 2; notes().some((note) => note.name === candidate); n++) candidate = `note-${stamp()}-${n}.${ext()}`;
  try {
    const written = await panelCall<NoteFile>("notes", "write", { scope: scope(), name: candidate, content: "" });
    await refresh();
    active.set(null);
    await open(written.name);
  } catch (error) {
    fail(error);
  }
}

async function removeActive(): Promise<void> {
  const current = active();
  if (current === null) return;
  if (!confirmDelete()) {
    confirmDelete.set(true);
    setTimeout(() => confirmDelete.set(false), 3000);
    return;
  }
  if (timer !== null) clearTimeout(timer);
  timer = null;
  dirty = false;
  try {
    await panelCall("notes", "remove", { scope: scope(), name: current });
    active.set(null);
    body.set("");
    baseName.set("");
    confirmDelete.set(false);
    status.set("saved");
    const list = await refresh();
    if (list[0] !== undefined) await open(list[0].name);
  } catch (error) {
    fail(error);
  }
}

/** Where an export is: waiting for the save dialog, or for the shell to write the chosen file. */
type ExportStage = "pick" | "write";

const exportStage = signal<ExportStage | null>(null);
const exportError = signal<string | null>(null);

function exportFailed(reason: unknown): void {
  exportStage.set(null);
  exportError.set(`${t("work.error")}: ${typeof reason === "string" && reason !== "" ? reason : t("common.notReady")}`);
}

/** Export opens the system's save dialog with `<name>.md`; the answer (`connectNotesExport`) writes the file. */
function exportNote(): void {
  if (active() === null || exportStage() !== null) return;
  exportStage.set("pick");
  exportError.set(null);
  host.post("ada.fs.pickSave", {
    title: t("notes.exportTitle"),
    suggestedName: fileName(),
    filters: ["md", "txt"],
  });
}

/** Listens for the dialog's answer and the write's. Call once from the root. */
export function connectNotesExport(): void {
  host.on<{ action?: unknown; token?: unknown; paths?: unknown; cancelled?: unknown; error?: unknown }>("ada.fs.picked", (data) => {
    if (exportStage() !== "pick" || data?.action !== "ada.fs.pickSave") return;
    if (typeof data.error === "string" && data.error !== "") return exportFailed(data.error);
    if (data.cancelled === true) {
      exportStage.set(null);
      return;
    }
    if (typeof data.token !== "string" || data.token === "") return exportFailed(null);
    exportStage.set("write");
    host.post("ada.fs.writeText", { token: data.token, text: body() });
  });
  host.on<{ path?: unknown; ok?: unknown; error?: unknown }>("ada.fs.written", (data) => {
    if (exportStage() !== "write") return;
    if (data?.ok === false) return exportFailed(data.error);
    exportStage.set(null);
  });
}

/** The editor of the open note, for Paste (it inserts where the caret is). */
let editorRef: EditorRef | null = null;

/** Copy puts the whole note on the system clipboard and says so for a moment (the legacy "Copied"). */
async function copyNote(): Promise<void> {
  if (active() === null) return;
  try {
    await Clipboard.writeText(body());
    status.set("copied");
    setTimeout(() => {
      if (status() === "copied") status.set(dirty ? "dirty" : "saved");
    }, 1400);
  } catch (error) {
    fail(error);
  }
}

/** Paste types the clipboard's text at the caret of the open note; the editor's change starts the autosave. */
async function pasteNote(): Promise<void> {
  if (active() === null) return;
  try {
    const text = await Clipboard.readText();
    if (text === "") return;
    if (editorRef !== null) editorRef.insert(text);
    else {
      body.set(`${body()}${text}`);
      edited();
    }
  } catch (error) {
    fail(error);
  }
}

/**
 * Loads the scope's notes; a changed scope first writes the open note and clears the editor.
 *
 * The dock builds the panel again every time the shell sends a layout, and the shell answers every
 * request of this panel with one. Asking again on each build would be a request loop (the app
 * stops it), so a scope that is already loaded or loading is not asked for twice.
 */
async function enter(next: string): Promise<void> {
  if (loadedScope === next) return;
  const previous = loadedScope;
  loadedScope = next;
  if (previous !== null) {
    if (dirty) await save();
    active.set(null);
    body.set("");
    baseName.set("");
    dirty = false;
    status.set("saved");
  }
  try {
    const list = await refresh();
    if (active() === null && list[0] !== undefined) await open(list[0].name);
  } catch (error) {
    fail(error);
  }
}

onPanelLeave("notes", () => query.set(""));

function words(text: string): number {
  return text.split(/\s+/).filter((word) => word !== "").length;
}

function shown(): NoteFile[] {
  const needle = query().trim().toLowerCase();
  return needle === "" ? notes() : notes().filter((note) => note.name.toLowerCase().includes(needle));
}

function statusText(): string {
  if (status() === "error") return failure() === null ? t("notes.error") : `${t("notes.error")}: ${failure()}`;
  return status() === "saving" ? t("notes.saving") : status() === "dirty" ? t("notes.unsaved") : status() === "copied" ? t("notes.copied") : t("notes.saved");
}

/** The save state as the legacy badge marks it: saved is green, saving is the primary tone, an error is red. */
function statusMark(): { icon: IconName; tone: BadgeToneName } {
  if (status() === "error") return { icon: "TriangleAlert", tone: "bad" };
  if (status() === "saving") return { icon: "Loader2", tone: "primary" };
  if (status() === "copied") return { icon: "Copy", tone: "primary" };
  if (status() === "dirty") return { icon: "Circle", tone: "neutral" };
  return { icon: "Check", tone: "success" };
}

function NoteRow(props: { note: NoteFile }) {
  return (
    <Button
      accessibilityLabel={`note-item ${props.note.name}`}
      onPress={() => void open(props.note.name)}
      class={
        active() === props.note.name
          ? `flex-row items-center gap-2 border border-primary/40 bg-primary/10 px-2 py-1.5 hover:bg-accent/60 ${FOCUS} ${DISABLED} ${round("control")}`
          : `flex-row items-center gap-2 border border-transparent px-2 py-1.5 hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("control")}`
      }
    >
      <Glyph name="FileText" size={GLYPH_SIZE.badge} tone={active() === props.note.name ? "primary" : "neutral"} />
      <Text class="line-clamp-1 min-w-0 flex-1 text-xs text-foreground">{stemOf(props.note.name)}</Text>
      <Badge text={extOf(props.note.name)} tone={extOf(props.note.name) === "md" ? "primary" : "neutral"} />
      <Text class="text-xs text-muted-foreground">{fmtDate(props.note.updatedAt).slice(0, 10)}</Text>
    </Button>
  );
}

/** The note editor; its cleanup drops the module ref when the note or panel goes away. */
function NoteEditor() {
  cleanup(() => {
    editorRef = null;
  });
  return (
    <Editor
      accessibilityLabel="note-editor"
      // Focus after the shell's own focus change for the press that opened the note.
      ref={(editor) => {
        editorRef = editor;
        void setTimeout(() => editor.focus(), 150);
      }}
      value={body()}
      language={ext() === "md" ? "markdown" : null}
      lineNumbers={false}
      softWrap
      folding={false}
      indentGuides={false}
      activeLine={false}
      fontSize={11}
      lineHeight={18}
      placeholder={t("notes.editorPlaceholder")}
      onChange={(event) => {
        body.set(event.value);
        edited();
      }}
      class="min-h-40 flex-1 bg-transparent p-1"
    />
  );
}

/** Per-project and global notes: a card per file, its name and extension, the legacy actions, autosaved. */
export function Notes() {
  effect(() => {
    const next = scope();
    untracked(() => void enter(next));
  });
  effect(() =>
    keymap.bind(
      "mod+s",
      () => {
        if (panelState().active === "notes" && active() !== null && (status() === "dirty" || status() === "error")) void save();
      },
      { when: "always" },
    ),
  );
  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-2 p-2.5" accessibilityLabel="panel-body-notes">
      <View class={`flex-row flex-wrap items-center gap-2 border border-border/80 bg-card p-2.5 ${round("card")}`}>
        <Glyph name="StickyNote" size={GLYPH_SIZE.nav} tone="warning" />
        <Text class="min-w-0 flex-1 text-xs font-medium text-muted-foreground" accessibilityLabel="notes-count">
          {`${notes().length} ${t("panel.notes")}`}
        </Text>
        <View class="min-w-0 flex-row flex-wrap items-center gap-2">
        <Tabs indicatorClass="bottom-0 h-0.5 rounded-full bg-primary" class="flex-row flex-wrap gap-2">
          <Tab
            accessibilityLabel="notes-scope-project"
            selected={scopeChoice() === "project"}
            disabled={currentProject() === null}
            onPress={() => scopeChoice.set("project")}
            class={`px-1.5 py-1 hover:bg-accent/50 ${FOCUS} ${DISABLED} ${round("chip")}`}
          >
            <Text class={scopeChoice() === "project" ? "text-xs text-foreground" : "text-xs text-muted-foreground"}>
              {t("notes.project")}
            </Text>
          </Tab>
          <Tab
            accessibilityLabel="notes-scope-global"
            selected={scopeChoice() === "global"}
            onPress={() => scopeChoice.set("global")}
            class={`px-1.5 py-1 hover:bg-accent/50 ${FOCUS} ${DISABLED} ${round("chip")}`}
          >
            <Text class={scopeChoice() === "global" ? "text-xs text-foreground" : "text-xs text-muted-foreground"}>
              {t("notes.global")}
            </Text>
          </Tab>
        </Tabs>
        <ActionButton small icon="FilePlus2" label={t("panel.newNote")} accessibilityLabel="notes-new" onPress={() => void createNote()} />
        </View>
      </View>

      {notes().length === 0 ? null : (
        <View class={`gap-1.5 border border-border/80 bg-card p-2 ${round("card")}`}>
          {notes().length > 4 ? (
            <View class={`flex-row items-center gap-1.5 border border-border/80 bg-input px-2 hover:border-ring/70 ${round("control")}`}>
              <Glyph name="Search" size={GLYPH_SIZE.badge} tone="neutral" />
              <Input
                accessibilityLabel="notes-search"
                value={query()}
                onChange={(event) => query.set(event.value)}
                placeholder={t("notes.search")}
                class="h-7 min-w-0 flex-1 bg-transparent text-xs text-foreground"
              />
            </View>
          ) : null}
          <Scroll class="max-h-36 overflow-hidden" contentClass="gap-1" accessibilityLabel="notes-list">
            {shown().length === 0 ? (
              <Text class="px-1 py-2 text-xs text-muted-foreground">{t("notes.noMatch")}</Text>
            ) : (
              shown().map((note) => <NoteRow note={note} />)
            )}
          </Scroll>
        </View>
      )}

      {active() === null ? (
        <EmptyState
          icon="StickyNote"
          text={t("notes.empty")}
          label="notes-empty"
          action={{ label: t("panel.newNote"), icon: "FilePlus2", accessibilityLabel: "notes-empty-new", onPress: () => void createNote() }}
        />
      ) : (
        <View class={`min-h-72 flex-1 border border-border/80 bg-card ${round("card")}`}>
          <View class="gap-1.5 border-b border-border/60 p-2">
            <View class="flex-row items-center gap-1.5">
              <Input
                accessibilityLabel="note-name"
                value={baseName()}
                onChange={(event) => {
                  baseName.set(event.value);
                  edited();
                }}
                placeholder={t("notes.namePlaceholder")}
                class={`h-8 min-w-0 flex-1 border border-border/80 bg-input px-2 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
              />
              <ChipGroup
                small
                field="note-ext"
                value={ext()}
                options={["md", "txt"]}
                onChange={(value) => {
                  ext.set(value as Ext);
                  edited();
                }}
              />
            </View>
            <ActionToolbar class="flex-row flex-wrap items-center gap-0.5">
              <ActionToolbarGroup class="flex-row items-center gap-0.5">
                <IconButton icon="Save" label="notes-save" hint={t("notes.save")} size={GLYPH_SIZE.section} disabled={status() !== "dirty" && status() !== "error"} onPress={() => void save()} />
                <IconButton icon="Copy" label="notes-copy" hint={t("notes.copy")} size={GLYPH_SIZE.section} onPress={() => void copyNote()} />
                <IconButton icon="ClipboardPaste" label="notes-paste" hint={t("notes.paste")} size={GLYPH_SIZE.section} onPress={() => void pasteNote()} />
                <IconButton icon="Download" label="notes-export" hint={t("notes.exportTitle")} size={GLYPH_SIZE.section} disabled={exportStage() !== null} onPress={exportNote} />
              </ActionToolbarGroup>
              <ActionToolbarSeparator />
              <ActionToolbarGroup class="flex-row items-center gap-0.5">
                <IconButton
                  icon="Trash2"
                  label="notes-delete"
                  hint={confirmDelete() ? t("notes.confirmDelete") : t("panel.deleteNote")}
                  size={GLYPH_SIZE.section}
                  color={confirmDelete() ? "destructive" : "foreground"}
                  onPress={() => void removeActive()}
                />
              </ActionToolbarGroup>
              <View class="flex-1" />
              <View class="min-w-0 shrink">
                <Badge label="notes-status" text={statusText()} tone={statusMark().tone} icon={statusMark().icon} />
              </View>
            </ActionToolbar>
          </View>
          <NoteEditor />
          {exportError() === null ? null : (
            <View class="flex-row items-center gap-1.5 border-t border-border/40 px-2 py-1" accessibilityLabel="notes-export-error">
              <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone="destructive" />
              <Text class="min-w-0 flex-1 text-xs text-destructive">{exportError()}</Text>
            </View>
          )}
          <View class="flex-row flex-wrap items-center justify-between gap-x-2 gap-y-0.5 border-t border-border/40 px-2 py-1">
            <Text class="text-xs text-muted-foreground" accessibilityLabel="notes-hint">
              {t("notes.hint")}
            </Text>
            <Text class="text-xs text-muted-foreground" accessibilityLabel="notes-counts">
              {`${words(body())} ${t("notes.words")} · ${body().length} ${t("notes.chars")}`}
            </Text>
          </View>
        </View>
      )}
    </Scroll>
  );
}
