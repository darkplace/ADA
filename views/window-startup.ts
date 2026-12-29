import { platform, untracked } from "nsh";
import { currentWindow, isAvailable, type WindowRef } from "nsh/desktop";
import { settingBool } from "./store";

/**
 * Maximizes the standalone window once on macOS and Windows when `startMaximized` is on. Linux
 * keeps the GTK host's own maximize. The setting is read once: a later change never re-applies it.
 */
export function applyStartupWindowMode(): void {
  if (platform.os !== "macos" && platform.os !== "windows") return;
  if (!isAvailable) return;
  if (!untracked(() => settingBool("startMaximized"))) return;
  let win: WindowRef | null = null;
  try {
    win = currentWindow();
  } catch {
    return;
  }
  if (!win || typeof win.setMode !== "function") return;
  try {
    win.setMode("maximized");
  } catch {
    // A headless host without a real window keeps the app usable.
  }
}
