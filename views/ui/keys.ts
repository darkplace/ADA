// Shortcut labels and chord matching for the OS the app runs on: one helper shared by
// Settings > Shortcuts, the title bar, the command palette and localized shortcut hints.
// macOS uses the real glyphs (`⌘ ⌥ ⇧ ⌃`) with no separators; Linux and Windows use
// `Ctrl`, `Alt` and `Shift` joined by `+`.
import { platform } from "nsh";

export interface ShortcutSpec {
  mod?: boolean;
  alt?: boolean;
  shift?: boolean;
  ctrl?: boolean;
  key: string;
}

export type ShortcutOs = string | undefined;

export interface ChordEvent {
  key?: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  modifiers?: {
    control?: boolean;
    alt?: boolean;
    shift?: boolean;
    platform?: boolean;
    altGraph?: boolean;
  };
  getModifierState?: (key: string) => boolean;
}

const isMac = (os: ShortcutOs = platform.os): boolean => os === "macos";

/** `mod` glyph: `⌘` on macOS, `Ctrl` elsewhere. */
export function modGlyph(os: ShortcutOs = platform.os): string {
  return isMac(os) ? "⌘" : "Ctrl";
}

/** `alt` glyph: `⌥` on macOS, `Alt` elsewhere. */
export function altGlyph(os: ShortcutOs = platform.os): string {
  return isMac(os) ? "⌥" : "Alt";
}

/** `shift` glyph: `⇧` on macOS, `Shift` elsewhere. */
export function shiftGlyph(os: ShortcutOs = platform.os): string {
  return isMac(os) ? "⇧" : "Shift";
}

/** `ctrl` glyph: `⌃` on macOS, `Ctrl` elsewhere (distinct from `mod` off macOS only in intent). */
export function ctrlGlyph(os: ShortcutOs = platform.os): string {
  return isMac(os) ? "⌃" : "Ctrl";
}

const KEY_LABELS: Record<string, string> = {
  enter: "Enter",
  return: "Enter",
  escape: "Esc",
  esc: "Esc",
  tab: "Tab",
  space: "Space",
  backspace: "Backspace",
  delete: "Delete",
  insert: "Insert",
  up: "↑",
  down: "↓",
  left: "←",
  right: "→",
  pageup: "PageUp",
  pagedown: "PageDown",
  home: "Home",
  end: "End",
  plus: "+",
  minus: "-",
  comma: ",",
};

const keyLabel = (raw: string): string => {
  const key = raw.trim();
  if (key === "") return "";
  const mapped = KEY_LABELS[key.toLowerCase()];
  if (mapped !== undefined) return mapped;
  if (key.length === 1) return key.toUpperCase();
  if (/^f\d+$/i.test(key)) return key.toUpperCase();
  return key[0]!.toUpperCase() + key.slice(1);
};

/** Splits a chord written as `mod+shift+n` into its modifiers and key. */
export function parseChord(chord: string): ShortcutSpec {
  const parts = chord.trim().toLowerCase().split("+");
  const rawKey = parts.pop() ?? "";
  const spec: ShortcutSpec = { key: rawKey === "" ? "plus" : rawKey };
  for (const part of parts) {
    if (part === "mod" || part === "cmdorctrl") spec.mod = true;
    else if (part === "alt" || part === "option" || part === "opt") spec.alt = true;
    else if (part === "shift") spec.shift = true;
    else if (part === "ctrl" || part === "control") spec.ctrl = true;
  }
  return spec;
}

/** One shortcut as the person reads it: `⌘⇧N` on macOS, `Ctrl+Shift+N` elsewhere. */
export function shortcutLabel(spec: string | ShortcutSpec, os: ShortcutOs = platform.os): string {
  const chord = typeof spec === "string" ? parseChord(spec) : spec;
  const name = keyLabel(chord.key);
  if (isMac(os)) {
    const glyphs: string[] = [];
    if (chord.mod === true) glyphs.push(modGlyph(os));
    if (chord.alt === true) glyphs.push(altGlyph(os));
    if (chord.shift === true) glyphs.push(shiftGlyph(os));
    if (chord.ctrl === true) glyphs.push(ctrlGlyph(os));
    return `${glyphs.join("")}${name}`;
  }
  const words: string[] = [];
  const push = (word: string): void => {
    if (!words.includes(word)) words.push(word);
  };
  if (chord.mod === true) push(modGlyph(os));
  if (chord.alt === true) push(altGlyph(os));
  if (chord.shift === true) push(shiftGlyph(os));
  if (chord.ctrl === true) push(ctrlGlyph(os));
  return words.length === 0 ? name : `${words.join("+")}+${name}`;
}

/**
 * Replaces `{chord}` placeholders in localized strings (`{mod+shift+b}`, `{alt+s}`,
 * `{mod+enter}`) with the OS's own shortcut label. The dictionaries keep the placeholders so
 * every surface shares this helper instead of hardcoding `Ctrl` or `Alt`.
 */
export function localizeShortcuts(text: string, os: ShortcutOs = platform.os): string {
  return text.replace(/\{((?:mod|alt|shift|ctrl)(?:\+[^}\s]+)+)\}/g, (_match, chord: string) => shortcutLabel(chord, os));
}

const normalizeKey = (raw: string | undefined): string => {
  if (raw === undefined || raw === "") return "";
  const trimmed = raw.trim();
  if (trimmed === " ") return "space";
  const lower = trimmed.toLowerCase();
  const map: Record<string, string> = {
    arrowup: "up",
    arrowdown: "down",
    arrowleft: "left",
    arrowright: "right",
    pageup: "pageup",
    pagedown: "pagedown",
    spacebar: "space",
    up: "up",
    down: "down",
    left: "left",
    right: "right",
    enter: "enter",
    return: "enter",
    escape: "escape",
    esc: "escape",
    tab: "tab",
    backspace: "backspace",
    delete: "delete",
    insert: "insert",
    home: "home",
    end: "end",
  };
  if (map[lower] !== undefined) return map[lower]!;
  if (trimmed === ",") return ",";
  if (trimmed === "+") return "plus";
  if (trimmed === "-") return "minus";
  return lower;
};

const normalizeCode = (raw: string | undefined): string => {
  if (raw === undefined || raw === "") return "";
  const lower = raw.toLowerCase();
  const map: Record<string, string> = {
    arrowup: "up",
    arrowdown: "down",
    arrowleft: "left",
    arrowright: "right",
    pageup: "pageup",
    pagedown: "pagedown",
    space: "space",
    comma: ",",
    enter: "enter",
    numpadenter: "enter",
    escape: "escape",
    tab: "tab",
    backspace: "backspace",
    delete: "delete",
    insert: "insert",
    home: "home",
    end: "end",
  };
  if (map[lower] !== undefined) return map[lower]!;
  if (lower.startsWith("key")) return lower.slice(3);
  if (lower.startsWith("digit")) return lower.slice(5);
  if (lower.startsWith("numpad")) return lower.slice(6);
  return lower;
};

const chordKey = (raw: string): string => {
  const back: Record<string, string> = { "↑": "up", "↓": "down", "←": "left", "→": "right", "+": "plus", "-": "minus", ",": "," };
  if (back[raw] !== undefined) return back[raw]!;
  const lower = raw.toLowerCase();
  if (lower === "comma") return ",";
  return normalizeKey(raw) || normalizeKey(KEY_LABELS[lower]);
};

/**
 * Whether a key event matches a chord. `mod` is Command on macOS and Control elsewhere; the
 * other modifiers are the physical Control, Alt/Option and Shift keys. Accepts DOM-style
 * events (`ctrlKey`/`metaKey`) and NSH `KeyEvent`s (`modifiers`).
 */
export function matchesChord(event: ChordEvent | null | undefined, chord: string | ShortcutSpec, os: ShortcutOs = platform.os): boolean {
  if (event === null || event === undefined) return false;
  const spec = typeof chord === "string" ? parseChord(chord) : chord;
  const modifiers = event.modifiers;
  const control = modifiers ? modifiers.control === true : event.ctrlKey === true || event.getModifierState?.("Control") === true;
  const alt = modifiers ? modifiers.alt === true : event.altKey === true || event.getModifierState?.("Alt") === true;
  const shift = modifiers ? modifiers.shift === true : event.shiftKey === true || event.getModifierState?.("Shift") === true;
  const platformKey = modifiers ? modifiers.platform === true : event.metaKey === true || event.getModifierState?.("Meta") === true;
  const altGraph = modifiers ? modifiers.altGraph === true : event.getModifierState?.("AltGraph") === true;
  if (altGraph) return false;
  const mac = isMac(os);
  const wantMod = spec.mod === true;
  const wantControl = spec.ctrl === true || (wantMod && !mac);
  const wantPlatform = wantMod && mac;
  if (control !== wantControl || alt !== (spec.alt === true) || shift !== (spec.shift === true) || platformKey !== wantPlatform) {
    return false;
  }
  const wanted = chordKey(spec.key);
  return normalizeKey(event.key) === wanted || normalizeCode(event.code) === wanted;
}
