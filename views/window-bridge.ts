// The desktop window actions the shell delegates to the views and the app lifecycle events that
// bring the main window back. On macOS and Windows the Rust host cannot drive the NSH standalone
// window itself, so `ada.window.action` asks the views to call `nsh/desktop`; Linux keeps its GTK
// path. `reopen` (Dock/Finder, a later launch) and `secondInstance` (nsh.json `singleInstance`)
// show and focus the existing window and never open a second one.
import { cleanup, host } from "nsh";
import { Application, currentWindow, isAvailable, type WindowRef } from "nsh/desktop";

export type WindowAction = "hide" | "show" | "focus";

let connected = false;

/** The main window while `App` renders; `null` off desktops or without the window API. */
export function desktopWindow(): WindowRef | null {
  if (!isAvailable) return null;
  try {
    const win = currentWindow();
    if (!win) return null;
    if (typeof win.show !== "function" || typeof win.hide !== "function" || typeof win.focus !== "function") {
      return null;
    }
    return win;
  } catch {
    return null;
  }
}

/** Brings the window back and focuses it; a host without a real surface keeps the app usable. */
export function showWindow(win: WindowRef | null): void {
  if (win === null) return;
  try {
    win.show();
  } catch {
    // A headless host without a real window keeps the app usable.
  }
  try {
    win.focus();
  } catch {
    // Focus may be unavailable while the window has no real surface.
  }
}

/** Reads the `ada.window.action` payload, ignoring unknown or malformed actions. */
export function windowAction(data: unknown): WindowAction | null {
  if (data === null || typeof data !== "object") return null;
  const action = (data as Record<string, unknown>).action;
  return action === "hide" || action === "show" || action === "focus" ? action : null;
}

/** Runs one action on the window; a missing or not-yet-ready window is ignored without error. */
export function applyWindowAction(win: WindowRef | null, data: unknown): void {
  const action = windowAction(data);
  if (action === null || win === null) return;
  try {
    if (action === "hide") win.hide();
    else if (action === "show") win.show();
    else win.focus();
  } catch {
    // The window is not ready yet or has no surface: ignoring the action keeps the shell calm.
  }
}

/**
 * Connects the views to the shell's window actions and to the app lifecycle. Called once from the
 * root while the main window exists; listeners are released with the root. A window that is not
 * ready yet receives no action: the event is dropped, never raised as an error.
 */
export function connectWindowBridge(win: WindowRef | null = desktopWindow()): void {
  if (connected) return;
  connected = true;
  let stopHost: (() => void) | null = null;
  let stopReopen: (() => void) | null = null;
  let stopSecond: (() => void) | null = null;
  try {
    stopHost = host.on<unknown>("ada.window.action", (data) => applyWindowAction(win, data));
  } catch {
    stopHost = null;
  }
  try {
    stopReopen = Application.on("reopen", () => showWindow(win));
  } catch {
    stopReopen = null;
  }
  try {
    stopSecond = Application.on("secondInstance", () => showWindow(win));
  } catch {
    stopSecond = null;
  }
  cleanup(() => {
    connected = false;
    for (const stop of [stopHost, stopReopen, stopSecond]) {
      try {
        stop?.();
      } catch {
        // The host already dropped the listener.
      }
    }
  });
}
