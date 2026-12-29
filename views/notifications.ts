// Native OS notifications: the shell emits `ada.notify` `{ title, body }` after a task finishes,
// fails or waits; the views turn it into a system notification carrying ADA's own icon and
// reveal the main window when the notification is pressed.
import { cleanup, host, Notifications } from "nsh";
import { currentWindow, type WindowRef } from "nsh/desktop";
import { appWindow } from "./app-tray";

export interface NotifyPayload {
  title: string;
  body: string;
}

let connected = false;
let sequence = 0;

/** Validates the `ada.notify` payload: an empty title is ignored instead of throwing in `show`. */
export function notificationPayload(data: unknown): NotifyPayload | null {
  if (data === null || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  const title = typeof record.title === "string" ? record.title.trim() : "";
  if (title === "") return null;
  const body = typeof record.body === "string" ? record.body : "";
  return { title, body };
}

/** Captures the main window while App renders; `null` off the desktops or without a window API. */
function mainWindow(): WindowRef | null {
  try {
    const win = appWindow();
    if (win !== null) return win;
  } catch {
    // No desktop window bridge.
  }
  try {
    const win = currentWindow();
    return win && typeof win.show === "function" ? win : null;
  } catch {
    return null;
  }
}

/** Brings the hidden or minimized main window back and focuses it after a notification press. */
function revealWindow(win: WindowRef | null): void {
  if (win === null) return;
  try {
    const state = win.state();
    if (state === null || !state.visible || state.minimized) win.show();
  } catch {
    try {
      win.show();
    } catch {
      // Window unavailable (headless host).
    }
  }
  try {
    win.focus();
  } catch {
    // Focus unavailable while the window has no surface.
  }
}

async function showNativeNotification(payload: NotifyPayload): Promise<void> {
  try {
    let permission = await Notifications.permission();
    if (permission === "default") permission = await Notifications.requestPermission();
    if (permission !== "granted") return;
    await Notifications.show({
      id: `ada-${++sequence}-${Date.now()}`,
      title: payload.title,
      body: payload.body,
    });
  } catch {
    // Denied, unavailable or a host without the capability: the app keeps running, with no fallback.
  }
}

/**
 * Connects the views to the native notification service: listens for `ada.notify`, asks for
 * permission when the platform allows it, shows each notification with a unique id, and reveals
 * the main window on press. Safe to call once from App; listeners are released with the root.
 */
export function connectNotifications(): void {
  if (connected) return;
  connected = true;
  const win = mainWindow();
  let stopHost: (() => void) | null = null;
  let stopPress: (() => void) | null = null;
  try {
    stopHost = host.on<unknown>("ada.notify", (data) => {
      const payload = notificationPayload(data);
      if (payload === null) return;
      void showNativeNotification(payload);
    });
  } catch {
    stopHost = null;
  }
  try {
    stopPress = Notifications.on("press", () => revealWindow(win));
  } catch {
    stopPress = null;
  }
  cleanup(() => {
    connected = false;
    try {
      stopHost?.();
    } catch {
      // The host already dropped the listener.
    }
    try {
      stopPress?.();
    } catch {
      // The native service already dropped the listener.
    }
  });
}
