// A project's visual identity: the allowlisted Lucide glyph, a native emoji, and a tint from the
// colour palette. Rendered in the sidebar rows and the project header, and chosen in one native
// dialog opened from either place.
import { Scroll, signal, Text, View } from "nsh";
import { Button, ColorSwatch, EmojiPicker, Input, Popover } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { ICONS, type IconName } from "../icons";
import { animated, setProjectIdentity, snapshot, t } from "../store";
import { ActionButton, DISABLED, FOCUS, HintBox, round, Tip } from "./kit";
import { DialogShell } from "./overlays";

/** The glyphs the host accepts in `glyph:<Name>` (`PROJECT_GLYPHS` in `ada-domain`). */
export const PROJECT_GLYPH_NAMES = [
  "Folder",
  "FolderKanban",
  "Rocket",
  "Wrench",
  "Palette",
  "Bot",
  "Gamepad2",
  "Globe",
  "Camera",
  "Music",
  "BookOpen",
  "Briefcase",
  "FlaskConical",
  "Code",
  "Sparkles",
  "Star",
  "Heart",
  "Zap",
  "Box",
  "PenTool",
  "Layers",
  "Database",
  "Cloud",
  "Shield",
  "Cpu",
  "Terminal",
  "Image",
  "Video",
  "Mic",
  "Map",
  "Compass",
  "Coffee",
  "Gift",
  "Trophy",
  "Anchor",
  "Feather",
  "Leaf",
  "Sun",
  "Moon",
  "Flame",
  "Snowflake",
] as const satisfies readonly IconName[];

export const PROJECT_GLYPHS: readonly IconName[] = PROJECT_GLYPH_NAMES;
const GLYPH_SET = new Set<string>(PROJECT_GLYPH_NAMES);
/** Every Lucide glyph the picker offers, alphabetically (the suggested 41 come first). */
export const ALL_PROJECT_GLYPHS: readonly IconName[] = (Object.keys(ICONS) as IconName[]).sort((a, b) =>
  a.localeCompare(b),
);
/** The host's safe glyph name (`PROJECT_GLYPHS` allowlist in `ada-domain`). */
const SAFE_GLYPH_NAME = /^[A-Za-z][A-Za-z0-9]{0,39}$/;

/** The tints the host accepts in `color` (`PROJECT_COLORS` in `ada-domain`), as Tailwind 500. */
export const PROJECT_COLORS: readonly { id: string; hex: string }[] = [
  { id: "red", hex: "#ef4444" },
  { id: "orange", hex: "#f97316" },
  { id: "amber", hex: "#f59e0b" },
  { id: "yellow", hex: "#eab308" },
  { id: "lime", hex: "#84cc16" },
  { id: "green", hex: "#22c55e" },
  { id: "emerald", hex: "#10b981" },
  { id: "teal", hex: "#14b8a6" },
  { id: "cyan", hex: "#06b6d4" },
  { id: "sky", hex: "#0ea5e9" },
  { id: "blue", hex: "#3b82f6" },
  { id: "indigo", hex: "#6366f1" },
  { id: "violet", hex: "#8b5cf6" },
  { id: "purple", hex: "#a855f7" },
  { id: "fuchsia", hex: "#d946ef" },
  { id: "pink", hex: "#ec4899" },
  { id: "rose", hex: "#f43f5e" },
  { id: "slate", hex: "#64748b" },
];

export type ProjectIcon =
  | { kind: "glyph"; name: IconName }
  | { kind: "emoji"; text: string }
  | { kind: "default" };

/** Reads a stored identity (`""`, `glyph:<Name>`, `emoji:<text>`); unknown values fall back to Folder. */
export function parseProjectIcon(icon: string | undefined | null): ProjectIcon {
  const value = icon ?? "";
  if (value.startsWith("glyph:")) {
    const name = value.slice("glyph:".length);
    if (SAFE_GLYPH_NAME.test(name) && name in ICONS) return { kind: "glyph", name: name as IconName };
  }
  if (value.startsWith("emoji:")) {
    const text = value.slice("emoji:".length);
    if (text !== "") return { kind: "emoji", text };
  }
  return { kind: "default" };
}

/** The CSS colour of a palette id, or `""` for the neutral default. */
export function projectColorHex(color: string | undefined | null): string {
  return PROJECT_COLORS.find((entry) => entry.id === color)?.hex ?? "";
}

/** A soft tint of the palette colour for the icon's chip, or `undefined` for the neutral default. */
export function projectColorSoft(color: string | undefined | null): string | undefined {
  const hex = projectColorHex(color);
  return hex === "" ? undefined : `color-mix(in srgb, ${hex} 18%, transparent)`;
}

function isRegional(code: number): boolean {
  return code >= 0x1f1e6 && code <= 0x1f1ff;
}

function isExtend(code: number): boolean {
  return (
    (code >= 0x0300 && code <= 0x036f) ||
    (code >= 0x1ab0 && code <= 0x1aff) ||
    (code >= 0x1dc0 && code <= 0x1dff) ||
    (code >= 0x20d0 && code <= 0x20ff) ||
    (code >= 0xfe20 && code <= 0xfe2f) ||
    code === 0xfe0f ||
    code === 0x20e3 ||
    (code >= 0x1f3fb && code <= 0x1f3ff) ||
    (code >= 0xe0020 && code <= 0xe007f)
  );
}

type SegmenterCtor = new (locale: string, options: { granularity: "grapheme" }) => {
  segment(input: string): Iterable<{ segment: string }>;
};

/** Splits text into user-perceived characters (one emoji, including ZWJ sequences, is one). */
export function splitGraphemes(text: string): string[] {
  const Segmenter = (Intl as unknown as { Segmenter?: SegmenterCtor }).Segmenter;
  if (Segmenter !== undefined) {
    const out: string[] = [];
    for (const part of new Segmenter("en", { granularity: "grapheme" }).segment(text)) out.push(part.segment);
    return out;
  }
  const parts = Array.from(text);
  const out: string[] = [];
  let current = "";
  let regionalRun = 0;
  for (const ch of parts) {
    const code = ch.codePointAt(0) ?? 0;
    if (current === "") {
      current = ch;
      regionalRun = isRegional(code) ? 1 : 0;
      continue;
    }
    const prev = Array.from(current).at(-1) ?? "";
    if (prev === "\u200d" || ch === "\u200d" || isExtend(code)) {
      current += ch;
      continue;
    }
    if (isRegional(code) && regionalRun === 1) {
      current += ch;
      regionalRun = 0;
      continue;
    }
    out.push(current);
    current = ch;
    regionalRun = isRegional(code) ? 1 : 0;
  }
  if (current !== "") out.push(current);
  return out;
}

/** `null` when the emoji text is empty or one grapheme of at most 16 units with no space or control. */
export function validateProjectEmoji(text: string): string | null {
  const value = text.trim();
  if (value === "") return null;
  if (/[\s\u0000-\u001f\u007f]/.test(value)) return "invalid";
  if (Array.from(value).length > 16) return "invalid";
  return splitGraphemes(value).length === 1 ? null : "invalid";
}

/** The stored identity value for the chosen glyph and emoji text (emoji wins when present). */
export function composeProjectIcon(glyph: IconName, emojiText: string): string {
  const text = emojiText.trim();
  if (text !== "") return `emoji:${text}`;
  return glyph === "Folder" ? "" : `glyph:${glyph}`;
}

/** The mark shown for a project: the default Folder glyph, an allowlisted glyph, or the native emoji. */
export function ProjectIdentityMark(props: {
  icon?: string;
  color?: string;
  size?: number;
  selected?: boolean;
}) {
  const emoji = (): string | null => {
    const parsed = parseProjectIcon(props.icon);
    return parsed.kind === "emoji" ? parsed.text : null;
  };
  const glyph = (): IconName => {
    const parsed = parseProjectIcon(props.icon);
    return parsed.kind === "glyph" ? parsed.name : "Folder";
  };
  const color = (): string => projectColorHex(props.color);
  const size = (): number => props.size ?? GLYPH_SIZE.section;
  return (
    <>
      {emoji() !== null ? (
        <View
          class={`shrink-0 items-center justify-center ${round("chip")}`}
          style={{
            width: size() + 6,
            height: size() + 6,
            ...(color() === "" ? {} : { backgroundColor: projectColorSoft(props.color) }),
          }}
        >
          <Text style={{ fontSize: size(), lineHeight: size() + 2 }}>{emoji() ?? ""}</Text>
        </View>
      ) : (
        <Glyph
          name={glyph()}
          size={size()}
          tint={color() === "" ? undefined : color()}
          tone={color() === "" ? (props.selected === true ? "primary" : "neutral") : undefined}
        />
      )}
    </>
  );
}

// ---- The selector dialog ----------------------------------------------------------------------

export const projectIdentityTarget = signal<string | null>(null);

export function openProjectIdentity(id: string): void {
  const project = snapshot().projects.find((row) => row.id === id);
  if (project !== undefined) {
    const parsed = parseProjectIcon(project.icon);
    draftGlyph.set(parsed.kind === "glyph" ? parsed.name : "Folder");
    draftEmoji.set(parsed.kind === "emoji" ? parsed.text : "");
    draftColor.set(project.color ?? "");
  }
  glyphPickerOpen.set(false);
  glyphQuery.set("");
  projectIdentityTarget.set(id);
}

export function closeProjectIdentity(): void {
  glyphPickerOpen.set(false);
  glyphQuery.set("");
  projectIdentityTarget.set(null);
}

const draftGlyph = signal<IconName>("Folder");
const draftEmoji = signal("");
const draftColor = signal("");
const glyphPickerOpen = signal(false);
const glyphQuery = signal("");
/** The app's recent emoji for the native picker: bases without skin tone, most recent first. */
const recentProjectEmojis = signal<string[]>([]);

export function ProjectIdentityDialog() {
  const target = () => projectIdentityTarget();
  const project = () => snapshot().projects.find((row) => row.id === target()) ?? null;
  const emojiError = (): string | null => (draftEmoji().trim() === "" ? null : validateProjectEmoji(draftEmoji()));
  const emojiValid = (): boolean => emojiError() === null;
  const chosenIcon = (): string => composeProjectIcon(draftGlyph(), draftEmoji());
  const previewIcon = (): string => (emojiValid() ? chosenIcon() : composeProjectIcon(draftGlyph(), ""));
  const pickEmoji = (value: { emoji: string; base: string }): void => {
    draftEmoji.set(value.emoji);
    const previous = recentProjectEmojis();
    recentProjectEmojis.set([value.base, ...previous.filter((item) => item !== value.base)].slice(0, 16));
  };
  const glyphMatches = (name: IconName): boolean => {
    const query = glyphQuery().trim().toLowerCase();
    return query === "" || name.toLowerCase().includes(query);
  };
  const suggestedGlyphs = (): IconName[] => PROJECT_GLYPHS.filter(glyphMatches);
  const otherGlyphs = (): IconName[] => ALL_PROJECT_GLYPHS.filter((name) => !GLYPH_SET.has(name) && glyphMatches(name));
  const chooseGlyph = (name: IconName): void => {
    draftEmoji.set("");
    draftGlyph.set(name);
    glyphPickerOpen.set(false);
    glyphQuery.set("");
  };
  const glyphButton = (name: IconName) => {
    const selected = (): boolean => draftEmoji().trim() === "" && draftGlyph() === name;
    const tint = (): string => projectColorHex(draftColor());
    return (
      <Tip tip={<HintBox text={name} />}>
        <Button
          accessibilityLabel={`project-glyph ${name}`}
          selected={selected()}
          onPress={() => chooseGlyph(name)}
          class={`size-8 shrink-0 items-center justify-center border ${selected() ? "border-primary bg-primary/15 ring-1 ring-primary hover:bg-primary/20" : "border-border/70 bg-background/40 hover:bg-accent active:bg-accent/80"} ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
        >
          <Glyph
            name={name}
            size={16}
            tint={tint() === "" ? undefined : tint()}
            tone={tint() === "" ? (selected() ? "primary" : "neutral") : undefined}
          />
        </Button>
      </Tip>
    );
  };
  const save = (): void => {
    const current = project();
    if (current === null || !emojiValid()) return;
    setProjectIdentity(current.id, chosenIcon(), draftColor());
    closeProjectIdentity();
  };
  return (
    <DialogShell
      open={target() !== null}
      testID="project-identity-dialog"
      label="project-identity-dialog"
      width={520}
      activeWhen={() => target() !== null}
      onClose={closeProjectIdentity}
    >
      <View class="min-h-0 gap-3" accessibilityLabel="project-identity-picker">
        <View class="flex-row items-center gap-2">
          <Glyph name="Palette" size={GLYPH_SIZE.card} tone="primary" />
          <Text class="min-w-0 flex-1 truncate text-base font-semibold text-foreground">{t("project.icon")}</Text>
          <Tip tip={<HintBox text={t("common.close")} />}>
            <Button
              accessibilityLabel="project-identity-close"
              onPress={closeProjectIdentity}
              class={`size-8 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
            >
              <Glyph name="X" size={GLYPH_SIZE.action} tone="neutral" />
            </Button>
          </Tip>
        </View>
        <Scroll class="min-h-0" contentClass="gap-3" style={{ maxHeight: 472 }}>
          <View
            class={`flex-row items-center gap-4 border border-border/70 bg-background/50 p-4 ${round("card")}`}
            accessibilityLabel="project-identity-preview"
          >
            <View
              testID="project-identity-preview-tint"
              class={`size-16 shrink-0 items-center justify-center border border-border/60 ${round("card")}`}
              style={{ backgroundColor: projectColorSoft(draftColor()) }}
            >
              <ProjectIdentityMark icon={previewIcon()} color={draftColor()} size={38} selected />
            </View>
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.iconPreview")}</Text>
              <Text class="line-clamp-1 text-base font-semibold text-foreground">{project()?.name ?? ""}</Text>
            </View>
          </View>
          <View class="gap-2" accessibilityLabel="project-identity-glyphs">
            <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.glyphs")}</Text>
            <Popover
              open={glyphPickerOpen()}
              onOpenChange={(event) => {
                if (event.open) glyphQuery.set("");
                glyphPickerOpen.set(event.open);
              }}
              onCancel={() => glyphPickerOpen.set(false)}
              placement="bottom"
              align="start"
              offset={6}
              closeOnEscape
              closeOnPressOutside
              popupClass={`w-80 max-w-full border border-border bg-popover p-2 shadow-lg ${round("surface")}`}
              trigger={
                <Button
                  accessibilityLabel="project-glyph-picker-trigger"
                  expanded={glyphPickerOpen()}
                  hasPopup
                  class={`min-w-0 flex-row items-center gap-2 self-start border border-border/70 bg-background/40 px-2.5 py-1.5 hover:bg-accent active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
                >
                  <Glyph
                    name={draftGlyph()}
                    size={GLYPH_SIZE.section}
                    tint={projectColorHex(draftColor()) === "" ? undefined : projectColorHex(draftColor())}
                    tone={projectColorHex(draftColor()) === "" ? "neutral" : undefined}
                  />
                  <Text class="text-sm font-medium text-foreground">{t("project.glyphPick")}</Text>
                  <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
                </Button>
              }
            >
              <View class="min-w-0 gap-2" accessibilityLabel="project-glyph-picker">
                <View class="flex-row items-center gap-1.5">
                  <Glyph name="Search" size={GLYPH_SIZE.action} tone="neutral" />
                  <Input
                    accessibilityLabel="project-glyph-search"
                    value={glyphQuery()}
                    onChange={(event) => glyphQuery.set(event.value)}
                    placeholder={t("common.search")}
                    autoFocus
                    class={`h-8 min-w-0 flex-1 border border-input bg-input px-2 text-sm text-foreground ${FOCUS} ${round("control")}`}
                  />
                </View>
                <Scroll class="min-h-0 w-full" contentClass="gap-2" style={{ maxHeight: 192 }}>
                  {suggestedGlyphs().length === 0 ? null : (
                    <View class="gap-1" accessibilityLabel="project-glyph-suggested">
                      <Text class="px-0.5 text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.glyphSuggested")}</Text>
                      <View class="flex-row flex-wrap gap-1">{suggestedGlyphs().map(glyphButton)}</View>
                    </View>
                  )}
                  {otherGlyphs().length === 0 ? null : (
                    <View class="gap-1" accessibilityLabel="project-glyph-all">
                      <Text class="px-0.5 text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.glyphAll")}</Text>
                      <View class="flex-row flex-wrap gap-1">{otherGlyphs().map(glyphButton)}</View>
                    </View>
                  )}
                </Scroll>
              </View>
            </Popover>
          </View>
          <View class="gap-2" accessibilityLabel="project-identity-colors">
            <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.color")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Tip tip={<HintBox text={t("common.default")} />}>
                <Button
                  accessibilityLabel="project-color default"
                  selected={draftColor() === ""}
                  onPress={() => draftColor.set("")}
                  class={`size-8 shrink-0 items-center justify-center border ${draftColor() === "" ? "border-primary bg-primary/15 ring-1 ring-primary hover:bg-primary/20" : "border-border/70 bg-background/40 hover:bg-accent active:bg-accent/80"} ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
                >
                  <Glyph name="CircleSlash" size={GLYPH_SIZE.action} tone={draftColor() === "" ? "primary" : "neutral"} />
                </Button>
              </Tip>
              {PROJECT_COLORS.map((color) => {
                const selected = (): boolean => draftColor() === color.id;
                return (
                  <Tip tip={<HintBox text={color.id} />}>
                    <ColorSwatch
                      color={color.hex}
                      accessibilityLabel={`project-color ${color.id}`}
                      accessibilityState={{ selected: selected() }}
                      onPress={() => draftColor.set(color.id)}
                      class={`size-8 shrink-0 items-center justify-center border ${selected() ? "border-primary ring-2 ring-primary ring-offset-2 ring-offset-background" : "border-border/70"} hover:opacity-90 active:opacity-80 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
                    >
                      {selected() ? <Glyph name="Check" size={GLYPH_SIZE.card} color="primary-foreground" /> : null}
                    </ColorSwatch>
                  </Tip>
                );
              })}
            </View>
          </View>
          <View class="gap-2" accessibilityLabel="project-identity-emoji">
            <View class="flex-row items-center gap-2">
              <Text class="min-w-0 flex-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.emoji")}</Text>
              {draftEmoji().trim() === "" ? null : (
                <ActionButton
                  label={t("project.emojiClear")}
                  accessibilityLabel="project-emoji-clear"
                  small
                  onPress={() => draftEmoji.set("")}
                />
              )}
            </View>
            <EmojiPicker
              accessibilityLabel="project-emoji-picker"
              searchAccessibilityLabel="project-emoji-search"
              columns={8}
              groups={["recent", "smileysEmotion", "peopleBody", "animalsNature", "foodDrink", "travelPlaces", "activities", "objects", "symbols", "flags"]}
              recent={recentProjectEmojis()}
              searchable
              placeholder={t("common.search")}
              onSelect={(event) => pickEmoji(event)}
              onCancel={closeProjectIdentity}
              class={`h-64 min-h-0 shrink-0 border border-border/80 bg-background p-1.5 ${round("card")}`}
              searchPrefix={<Glyph name="Search" size={GLYPH_SIZE.action} tone="neutral" />}
              searchBarClass="gap-1.5 pb-1.5"
              searchClass={`h-8 min-w-0 flex-1 border border-input bg-input px-2 text-sm text-foreground ${FOCUS} ${round("control")}`}
              listClass="min-h-0 flex-1"
              rowClass="gap-1"
              itemClass={`size-9 items-center justify-center hover:bg-accent active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS}`}
              itemStyle={{ fontSize: 20 }}
              groupClass="px-1 pt-2 pb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground"
            />
            {emojiError() === null ? (
              <Text class="text-xs text-muted-foreground">{t("project.emojiHint")}</Text>
            ) : (
              <Text class="text-xs text-destructive" accessibilityLabel="project-emoji-error">{t("project.emojiInvalid")}</Text>
            )}
          </View>
        </Scroll>
        <View class="flex-row items-center justify-end gap-2 border-t border-border/60 pt-3">
          <ActionButton label={t("common.cancel")} accessibilityLabel="project-identity-cancel" onPress={closeProjectIdentity} />
          <ActionButton
            icon="Save"
            label={t("common.save")}
            accessibilityLabel="project-identity-save"
            primary
            disabled={!emojiValid()}
            onPress={save}
          />
        </View>
      </View>
    </DialogShell>
  );
}
