// The native status item and the close-to-tray lifecycle on macOS and Windows:
// Linux keeps the Rust tray (`tray.rs`) and its own GTK close path.
import { cleanup, effect, platform } from "nsh";
import { Application, Tray, isAvailable, type MenuItem, type WindowRef } from "nsh/desktop";
import adaTray from "./assets/identity/ada-tray.png";
import { go, openProjectCreate, settingBool, snapshot, t } from "./store";
import { desktopWindow, showWindow } from "./window-bridge";

let connected = false;
let trayReady = false;

/** Captures the main window while `App` renders; null off the desktops or without the window API. */
export function appWindow(): WindowRef | null {
  return desktopWindow();
}

/** Whether the views own the tray and close-to-tray lifecycle on this platform (macOS/Windows). */
function usesAppTray(): boolean {
  return platform.os === "macos" || platform.os === "windows";
}

/** One tray label: the shell's snapshot value first, else the legacy `tray.*` key. */
function trayLabel(key: "open" | "newProject" | "settings" | "quit", legacyKey: string): string {
  const localized = snapshot().tray?.[key];
  if (typeof localized === "string" && localized.trim() !== "") return localized;
  return t(legacyKey);
}

/** The tray's tooltip is always ADA, never the old localized prose. */
function trayTooltip(): string {
  const tooltip = snapshot().tray?.tooltip;
  return typeof tooltip === "string" && tooltip.trim() !== "" ? tooltip.trim() : "ADA";
}

/**
 * Installs the macOS/Windows status item (always on while the app runs) and the close handler:
 * `closeToTray` on hides the window only while the status item is registered and leaves the app
 * alive; without a tray, or with the setting off, it quits. The window asks for `closePress`
 * (`closeOnPress: false`) so the click is ours; `Application.quit`, Cmd+Q and the tray's Quit
 * still end the app (`quitMode: "explicit"`). Reopen and second-instance bring the window back
 * through `window-bridge`.
 */
export function connectAppTray(win: WindowRef | null): void {
  if (!usesAppTray() || !isAvailable) return;
  if (connected) return;
  connected = true;
  try {
    Application.setQuitMode("explicit");
  } catch {
    // A host without the desktop lifecycle keeps its platform mode.
  }
  let stopQuit: (() => void) | null = null;
  try {
    // Cmd+Q and the platform's Quit ask first; an explicit Quit always ends the app, even hidden.
    stopQuit = Application.on("quitRequest", () => Application.quit());
  } catch {
    stopQuit = null;
  }
  cleanup(() => {
    try {
      stopQuit?.();
    } catch {
      // The host already dropped the listener.
    }
  });
  if (win !== null) {
    try {
      win.set({ closeOnPress: false });
    } catch {
      // Window attributes unavailable (headless tests): the tray still works.
    }
    let stopClose: (() => void) | null = null;
    try {
      stopClose = win.on("closePress", () => {
        if (settingBool("closeToTray") && trayReady) {
          try {
            win.hide();
          } catch {
            // Nothing to hide.
          }
        } else {
          try {
            Application.quit();
          } catch {
            // Quit is unavailable on this host.
          }
        }
      });
    } catch {
      stopClose = null;
    }
    cleanup(() => {
      try {
        stopClose?.();
      } catch {
        // The window already closed with the component.
      }
    });
  }
  effect(() => {
    // Reading the snapshot tray object tracks its localized labels.
    const menu: (MenuItem | null | undefined | false)[] = [
      { label: trayLabel("open", "tray.open"), onSelect: () => showWindow(win) },
      {
        label: trayLabel("newProject", "tray.newProject"),
        onSelect: () => {
          showWindow(win);
          go("projects");
          openProjectCreate();
        },
      },
      {
        label: trayLabel("settings", "tray.settings"),
        onSelect: () => {
          showWindow(win);
          go("settings");
        },
      },
      { type: "separator" },
      { label: trayLabel("quit", "tray.quit"), onSelect: () => Application.quit() },
    ];
    try {
      Tray.set({
        // PNG is drawn as a color bitmap on macOS (no template tint); the SVG was only a template.
        icon: adaTray,
        tooltip: trayTooltip(),
        menu,
        onClick: () => showWindow(win),
      });
      trayReady = true;
    } catch {
      trayReady = false;
    }
    // No cleanup here: a snapshot refresh re-runs this effect to update the item in place.
  });
  // The status item stays registered while the app lives; unmounting the root drops it.
  cleanup(() => {
    connected = false;
    trayReady = false;
    try {
      Tray.set(null);
    } catch {
      // Already gone with the app.
    }
  });
}
