// The interface and monospace stacks shared by the terminal and the appearance previews.
// MesloLGS NF ships as four `.ttf` styles (Regular, Bold, Italic, BoldItalic): importing them
// registers the families in NSH before the first frame and evaluates to the family name in the
// font's own `name` table ("MesloLGM Nerd Font Mono"), not the CSS alias "MesloLGS NF". The saved
// `uiFont`/`terminalFont` picks `system`, `meslo` (terminal only) or an installed family name; the
// rest of each stack is the OS fallback.
import { platform } from "nsh";
import { settingStr } from "../store";
import mesloRegular from "../assets/fonts/MesloLGS-NF-Regular.ttf";
import mesloBold from "../assets/fonts/MesloLGS-NF-Bold.ttf";
import mesloItalic from "../assets/fonts/MesloLGS-NF-Italic.ttf";
import mesloBoldItalic from "../assets/fonts/MesloLGS-NF-BoldItalic.ttf";

/** The four embedded Meslo styles, registered by the imports before the first frame. */
export const MESLO_FONTS = [mesloRegular, mesloBold, mesloItalic, mesloBoldItalic] as const;

/** The family the embedded Meslo files declare; `MesloLGS NF` is only the legacy CSS alias. */
export const MESLO_FAMILY = MESLO_FONTS[0] || "MesloLGM Nerd Font Mono";

/** Fallback lists when the shell publishes no catalog for the platform. */
export const UI_FONTS = ["system"] as const;
export const TERMINAL_FONTS = ["system", "meslo"] as const;

const MESLO_MONO_FALLBACKS = 'Menlo, Monaco, "SF Mono", monospace';

const UI_SYSTEM_STACK = (os: string = platform.os): string =>
  os === "macos"
    ? '"SF Pro Text", "SF Pro Display", system-ui, sans-serif'
    : os === "windows"
      ? '"Segoe UI Variable", "Segoe UI", system-ui, sans-serif'
      : "system-ui, sans-serif";

/** Legacy ids a settings document may still hold, each one naming an installed family. */
const LEGACY_UI_FAMILIES: Record<string, string> = { inter: "Inter", geist: "Geist" };
const LEGACY_TERMINAL_FAMILIES: Record<string, string> = {
  cascadia: "Cascadia Mono",
  jetbrains: "JetBrains Mono",
  fira: "Fira Code",
  ibm: "IBM Plex Mono",
};

const quoted = (family: string): string => `"${family}"`;

const familyName = (value: string): string =>
  value === "meslo" ? MESLO_FAMILY : (LEGACY_UI_FAMILIES[value] ?? LEGACY_TERMINAL_FAMILIES[value] ?? value);

/** The interface stack for `uiFont`: `system` follows the OS, a family falls back to it. */
export function uiFontStackFor(uiFont: string, os: string = platform.os): string {
  const system = UI_SYSTEM_STACK(os);
  if (uiFont === "" || uiFont === "system") return system;
  return `${quoted(familyName(uiFont))}, ${system}`;
}

/** The interface stack the saved `uiFont` setting names. */
export function uiStack(): string {
  return uiFontStackFor(settingStr("uiFont") || "system");
}

/** The terminal stack for `terminalFont`: `system`/`meslo` start with the embedded Meslo family. */
export function terminalFontStackFor(terminalFont: string): string {
  const fallbacks = `${quoted(MESLO_FAMILY)}, ${MESLO_MONO_FALLBACKS}`;
  if (terminalFont === "" || terminalFont === "system" || terminalFont === "meslo") return fallbacks;
  return `${quoted(familyName(terminalFont))}, ${fallbacks}`;
}

/** The terminal stack the saved `terminalFont` names, falling back to the legacy `monoFont`. */
export function terminalStack(): string {
  const chosen = settingStr("terminalFont");
  return terminalFontStackFor(chosen !== "" ? chosen : settingStr("monoFont") || "system");
}
