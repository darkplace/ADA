// The app's overlays over the native ones: a confirmation on `Dialog` and a side panel on `Sheet`.
// Both own Escape and the backdrop; the confirmation also puts the keyboard focus on its safe
// action, so Return never confirms a destructive write by accident.
import { Overlay, Scroll, Text, View, cleanup, effect, keymap, signal, untracked, type JSX, type ViewRef } from "nsh";
import { AlertDialog, type AlertDialogPresentation, Dialog, Sheet, Toast, ToastManager, ToastStack, type ToastEntry } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import type { IconName } from "../icons";
import { animated, notice, settingsError, t } from "../store";
import { ActionButton, IconButton, round } from "./kit";
import { ErrorBanner } from "./surfaces";

export { AlertDialog };

/** Options for `showAlertDialog`, a typed ergonomic wrapper over native `AlertDialog.show`. */
export interface ShowAlertDialogOptions {
  title: string;
  description?: string;
  confirmLabel: string;
  cancelLabel?: string;
  destructive?: boolean;
  closeOnEscape?: boolean;
  closeOnBackdropPress?: boolean;
  presentation?: AlertDialogPresentation;
}

/**
 * Shows a native system alert dialog (`AlertDialog.show`) with cancel and confirm actions,
 * resolving to `true` when the confirm action is chosen and `false` otherwise.
 */
export async function showAlertDialog(options: ShowAlertDialogOptions): Promise<boolean> {
  const result = await AlertDialog.show({
    title: options.title,
    description: options.description ?? null,
    presentation: options.presentation ?? "alert",
    closeOnEscape: options.closeOnEscape ?? true,
    closeOnBackdropPress: options.closeOnBackdropPress ?? false,
    actions: [
      {
        id: "cancel",
        label: options.cancelLabel ?? t("common.cancel"),
        role: "cancel",
      },
      {
        id: "confirm",
        label: options.confirmLabel,
        role: options.destructive === true ? "destructive" : "default",
      },
    ],
  });
  return result.action === "confirm";
}

/**
 * The frame of a dialog: the card the app's own dialogs are made of (the legacy refuses the system
 * `AlertDialog`). Escape and a press on the backdrop close it, and `onClose` hears both. `card`
 * replaces the frame's classes (the confirmation's bands, a modal that fills its height); the
 * backdrop is the legacy `black/50` unless the caller asks for the modals' deeper `black/70`.
 */
export function DialogShell(props: {
  open: boolean;
  testID?: string;
  /** The accessible name of the frame. */
  label?: string;
  /** Its widest measure in points; a narrower window gives it the window instead. */
  width?: number;
  /** It fills the height the window leaves (the modals), instead of growing with its content. */
  fillHeight?: boolean;
  /** The card's own frame classes: padding and gaps, or the bands of a larger dialog. */
  card?: string;
  /** The dim behind the card, from 0 to 1 (the legacy's `black/50`, the modals' `black/70`). */
  backdropOpacity?: number;
  /** The live state that shows it: Escape closes it at once while this is true, also from a field. */
  activeWhen?: () => boolean;
  /** How it enters and leaves (default `"fade"`). */
  animation?: "slide" | "fade" | "none";
  /** Finds the backdrop in tests (`id:`). */
  backdropTestID?: string;
  onClose: () => void;
  /** It finished appearing: where a caller puts the keyboard focus. */
  onOpen?: () => void;
  children?: JSX.Element;
}) {
  const backdrop = props.backdropOpacity ?? 0.5;
  // Escape closes at once, whatever has the keyboard focus: the native binding leaves a focused text
  // field first (the desktop's convention), which in a dialog with a prompt takes two presses.
  effect(() => {
    if (props.activeWhen === undefined || !props.activeWhen()) return;
    return keymap.bind("escape", props.onClose, { when: "always" });
  });
  return (
    <Dialog
      open={props.open}
      testID={props.testID}
      accessibilityLabel={props.label}
      animation={props.animation ?? "fade"}
      closeOnEscape
      closeOnBackdropPress
      // The native dialog is a transparent layer over the window. The popup fills it, with the
      // app's own backdrop under the card: the native one sits behind the popup and a popup that
      // fills the layer never lets a press reach it, so the dim and its close live inside.
      class="absolute inset-0 flex-col"
      style={{ width: "100%", height: "100%" }}
      // The runtime asks the app for a backdrop to know it may close on a press outside; the visible
      // dim is the one inside the popup, which is the layer that takes the presses.
      backdropStyle={{ backgroundColor: "transparent" }}
      onCancel={props.onClose}
      onOpen={props.onOpen}
      onOpenChange={(event) => {
        if (!event.open) props.onClose();
      }}
    >
      <View
        testID={props.backdropTestID}
        accessibilityLabel="dialog-backdrop"
        onPress={props.onClose}
        class="absolute inset-0"
        style={{ backgroundColor: `rgba(0, 0, 0, ${backdrop})` }}
      />
      {/* The box that centers the card takes no presses of its own: outside the card they reach the
          backdrop. A press inside the card belongs to the dialog. */}
      <View class="min-h-0 min-w-0 flex-1 flex-col items-center justify-center p-4" style={{ pointerEvents: "box-none" }}>
        <View
          onPress={() => {}}
          class={`min-h-0 min-w-0 flex-col ${props.card ?? `gap-3 bg-card p-4 text-card-foreground ${round("surface")} border border-border`}`}
          style={{ width: "100%", maxWidth: props.width ?? 416, maxHeight: "100%", ...(props.fillHeight === true ? { height: "100%" } : {}) }}
        >
          {props.children}
        </View>
      </View>
    </Dialog>
  );
}

/**
 * A destructive confirmation: its title, what it does in words, the safe action focused and the
 * action that confirms. Escape and the backdrop cancel. A confirmation that does not destroy
 * anything (turning Auto on) puts the focus on its confirm action, as the legacy does.
 */
export function ConfirmDialog(props: {
  open: boolean;
  testID?: string;
  /** The accessible name of the frame, when the page's tests call it something other than its title. */
  accessibilityLabel?: string;
  title: string;
  /** A glyph beside the title: the legacy dialogs carry the action's own. */
  icon?: IconName;
  /** The name of the thing the action removes, above the sentence. */
  subject?: string;
  subjectAccessibilityLabel?: string;
  /** The sentence under the title: what will be lost. */
  message?: string;
  messageAccessibilityLabel?: string;
  /** The shell's refusal: it keeps the dialog open with the reason. */
  error?: string;
  errorAccessibilityLabel?: string;
  /** The word of the action that confirms (the page's own, like "Delete"). */
  confirmLabel: string;
  confirmIcon?: IconName;
  confirmAccessibilityLabel?: string;
  /** The word of the safe action (Cancel, when the page keeps the legacy's). */
  cancelLabel?: string;
  cancelIcon?: IconName;
  cancelAccessibilityLabel?: string;
  destructive?: boolean;
  /** The action is running: its button is dimmed. */
  busy?: boolean;
  /** Extra content between the sentence and the error. */
  children?: JSX.Element;
  /** The live state that shows it (Escape closes it at once while this is true). */
  activeWhen?: () => boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  // The keyboard lands on the safe action: Cancel when the action destroys, Confirm when it does not.
  let safe: ViewRef | undefined;
  cleanup(() => {
    safe = undefined;
  });
  return (
    <DialogShell
      open={props.open}
      testID={props.testID}
      label={props.accessibilityLabel ?? props.title}
      width={448}
      card={`flex-col overflow-hidden border border-border bg-card text-card-foreground ${round("surface")}`}
      activeWhen={props.activeWhen}
      onClose={props.onCancel}
      onOpen={() => safe?.focus()}
    >
      <View class="shrink-0 flex-row items-center gap-2 border-b border-border px-4 py-2.5">
        {props.icon === undefined ? null : <Glyph name={props.icon} size={GLYPH_SIZE.card} tone={props.destructive === true ? "destructive" : "primary"} />}
        <Text class="min-w-0 flex-1 text-sm font-semibold text-foreground">{props.title}</Text>
      </View>
      <Scroll class="min-h-0" contentClass="gap-2 px-4 py-3">
        {props.subject === undefined ? null : (
          <Text class="line-clamp-2 text-sm font-medium text-foreground" accessibilityLabel={props.subjectAccessibilityLabel}>
            {props.subject}
          </Text>
        )}
        {props.message === undefined ? null : (
          <Text class="text-sm leading-relaxed text-muted-foreground" accessibilityLabel={props.messageAccessibilityLabel}>
            {props.message}
          </Text>
        )}
        {props.children}
        {props.error === undefined || props.error === "" ? null : (
          <ErrorBanner text={props.error} label={props.errorAccessibilityLabel} compact />
        )}
      </Scroll>
      <View class="shrink-0 flex-row items-center justify-end gap-2 border-t border-border px-4 py-2.5">
        <ActionButton
          small
          icon={props.cancelIcon}
          label={props.cancelLabel ?? t("common.cancel")}
          accessibilityLabel={props.cancelAccessibilityLabel}
          onPress={props.onCancel}
          ref={(node) => {
            if (props.destructive === true) safe = node;
          }}
        />
        <ActionButton
          small
          icon={props.confirmIcon}
          label={props.confirmLabel}
          accessibilityLabel={props.confirmAccessibilityLabel}
          primary={props.destructive !== true}
          destructive={props.destructive === true}
          disabled={props.busy === true}
          onPress={props.onConfirm}
          ref={(node) => {
            if (props.destructive !== true) safe = node;
          }}
        />
      </View>
    </DialogShell>
  );
}

/**
 * A panel at the edge of the window over the native `Sheet`: its title, its action, its close and
 * the page's content. Escape, the backdrop and the close action put it away.
 */
export function Drawer(props: {
  open: boolean;
  testID?: string;
  title: string;
  titleAccessibilityLabel?: string;
  side?: "left" | "right";
  /** Its width in points (28 rem without it): the panel's own, not the content's. */
  width?: number;
  /** What the header shows after the title, before the close. */
  action?: JSX.Element;
  /** The accessible label of the close action (a page's own name for it). */
  closeLabel?: string;
  closeHint?: string;
  onClose: () => void;
  children?: JSX.Element;
}) {
  const width = (): number => props.width ?? 448;
  const side = (): "left" | "right" => props.side ?? "right";
  return (
    <Sheet
      open={props.open}
      side={side()}
      accessibilityLabel={props.titleAccessibilityLabel ?? props.title}
      closeOnEscape
      closeOnBackdropPress
      // Size the sheet itself and cap it to the available width.
      popupClass={`flex-col border-border bg-card ${side() === "left" ? "border-r" : "border-l"}`}
      popupStyle={{ width: width(), maxWidth: "100%" }}
      backdropClass="bg-black/50"
      onOpenChange={(event) => {
        if (!event.open) props.onClose();
      }}
    >
      <View accessibilityLabel={props.testID} class="min-h-0 w-full flex-1 flex-col gap-3 p-4">
        <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border pb-2">
          <Text class="min-w-0 flex-1 line-clamp-1 text-sm font-semibold text-foreground" accessibilityLabel={props.titleAccessibilityLabel}>
            {props.title}
          </Text>
          {props.action ?? null}
          <IconButton icon="X" label={props.closeLabel ?? t("common.close")} hint={props.closeHint ?? t("common.close")} size={GLYPH_SIZE.action} onPress={props.onClose} />
        </View>
        {props.children}
      </View>
    </Sheet>
  );
}

/**
 * Non-intrusive application toast stack over native `nsh/base` `ToastManager` + `ToastStack` +
 * `Toast`, placed in an `Overlay`, reflecting transient `notice()` messages and `settingsError()`
 * failures. The manager owns timeouts and the exit lifecycle; the X and Escape dismiss at once.
 */
const TOAST_TIMEOUT_MS = 3500;
const toastManager = new ToastManager();
const toastEntries = signal<ToastEntry[]>([]);
const toastExpanded = signal(false);

type ToastSource = { kind: "notice"; text: string } | { kind: "error"; message: string };

const syncToasts = (): void => {
  toastEntries.set(toastManager.visible(4).filter((entry) => entry.status !== "ending"));
};

const clearToastSource = (id: string): void => {
  if (id === "notice" && notice() !== null) notice.set(null);
  if (id === "error" && settingsError() !== null) settingsError.set(null);
};

const dismissToast = (id: string): void => {
  toastManager.dismiss(id);
  clearToastSource(id);
  syncToasts();
};

export function AppToasts() {
  effect(() => {
    const current = notice();
    untracked(() => {
      if (current === null) {
        toastManager.dismiss("notice");
      } else {
        toastManager.push("notice", { kind: "notice", text: current.text } satisfies ToastSource, { timeout: TOAST_TIMEOUT_MS });
      }
      syncToasts();
    });
  });
  effect(() => {
    const current = settingsError();
    untracked(() => {
      if (current === null) {
        toastManager.dismiss("error");
      } else {
        toastManager.push("error", { kind: "error", message: current.message } satisfies ToastSource, { timeout: TOAST_TIMEOUT_MS });
      }
      syncToasts();
    });
  });
  effect(() => {
    const entries = toastEntries();
    if (entries.length === 0) return;
    const timer = setInterval(() => {
      const advanced = toastManager.advance(toastExpanded());
      if (!advanced.changed) return;
      for (const id of advanced.ending) {
        untracked(() => clearToastSource(id));
      }
      syncToasts();
    }, 100);
    return () => clearInterval(timer);
  });
  const dismissNewest = (): void => {
    const entries = toastEntries();
    const newest = entries[entries.length - 1];
    if (newest !== undefined) dismissToast(newest.id);
  };
  const shown = (): ToastEntry[] => toastEntries();
  return (
    <Overlay class="inset-x-0 bottom-0 items-end p-4" style={{ pointerEvents: "box-none" }}>
      {shown().length === 0 ? null : (
        <ToastStack
          placement="bottomRight"
          closeOnEscape
          onCancel={dismissNewest}
          onExpandedChange={(event) => toastExpanded.set(event.expanded)}
          class="w-80 max-w-full"
        >
          {shown().map((entry) => {
            const value = entry.value as ToastSource;
            const error = value.kind === "error";
            return (
              <Toast
                role={error ? "alert" : undefined}
                transitionStatus={entry.status}
                accessibilityLabel={error ? "app-toast-error" : "app-toast-notice"}
                onDismissRequest={() => dismissToast(entry.id)}
                startingClass={animated() ? "opacity-0 translate-y-2" : undefined}
                endingClass={animated() ? "opacity-0 translate-y-2" : undefined}
                class={`w-full flex-row items-center gap-2 border ${error ? "border-destructive/60" : "border-border/80"} bg-popover px-3 py-2 text-popover-foreground shadow-md ${round("card")} ${animated() ? "transition-all duration-150" : ""}`}
              >
                <Glyph name={error ? "TriangleAlert" : "Info"} size={GLYPH_SIZE.section} tone={error ? "destructive" : "primary"} />
                <Text class="min-w-0 flex-1 text-xs text-foreground">{error ? value.message : value.text}</Text>
                <IconButton
                  icon="X"
                  label={t("common.close")}
                  hint={t("common.close")}
                  size={GLYPH_SIZE.action}
                  onPress={() => dismissToast(entry.id)}
                />
              </Toast>
            );
          })}
        </ToastStack>
      )}
    </Overlay>
  );
}
