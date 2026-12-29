// The one permission control of the app: two modes (Ask = safe, Auto = act without asking), a
// ghost trigger with icon, label and chevron, a native menu with each mode's short description,
// and a confirmation before turning Auto on. Ask applies at once; Auto only after confirming.
import { signal, Text, View } from "nsh";
import { Button, Menu, MenuItem, type Align, type Placement } from "nsh/base";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../glyph";
import type { IconName } from "../icons";
import { t } from "../store";
import { DISABLED, FOCUS, fullTip, round, Tip } from "./kit";
import { ConfirmDialog } from "./overlays";

export type PermissionMode = "safety" | "auto";

/** Any stored permission value the snapshot or an old document may carry, as an effective mode. */
export function normalizePermissionMode(mode: string | null | undefined): PermissionMode {
  return mode === "auto" ? "auto" : "safety";
}

export const permissionLabelKey = (mode: PermissionMode): string => `permission.mode.${mode}`;
export const permissionDescriptionKey = (mode: PermissionMode): string => `permission.desc.${mode}`;
export const permissionIcon = (mode: PermissionMode): IconName => (mode === "auto" ? "Zap" : "ShieldQuestion");
export const permissionTone = (mode: PermissionMode): GlyphTone => (mode === "auto" ? "warning" : "neutral");

export interface PermissionPickerProps {
  /** The stored mode (a signal accessor). Legacy `ask` is shown as Ask (`safety`). */
  value: () => string;
  onChange: (mode: PermissionMode, confirmed: boolean) => void;
  disabled?: () => boolean;
  placement?: Placement;
  align?: Align;
  compact?: boolean;
  /** Optional overrides for a caller with its own labels. */
  labels?: Partial<Record<PermissionMode, { label?: string; description?: string }>>;
  /** Optional controlled open state, for a menu item that opens this picker. */
  open?: () => boolean;
  onOpenChange?: (open: boolean) => void;
}

const MODES: readonly PermissionMode[] = ["safety", "auto"];

const TRIGGER = (compact: boolean): string =>
  `${compact ? "h-7 px-2" : "h-8 px-2.5"} min-h-0 shrink-0 flex-row items-center gap-1.5 border border-transparent hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${FOCUS} ${DISABLED} ${round("control")}`;

const ITEM = (active: boolean): string =>
  `w-full flex-row items-start gap-2 px-2.5 py-2 text-xs text-popover-foreground hover:bg-accent focus:bg-accent ${active ? "bg-accent/60" : ""} ${round("control")}`;

export function PermissionPicker(props: PermissionPickerProps) {
  const internalOpen = signal(false);
  const autoConfirm = signal(false);
  const opened = (): boolean => (props.open !== undefined ? props.open() : internalOpen());
  const setOpened = (next: boolean): void => {
    if (props.onOpenChange !== undefined) props.onOpenChange(next);
    else internalOpen.set(next);
  };
  const disabled = (): boolean => props.disabled?.() === true;
  const rawValue = (): string => props.value();
  const mode = (): PermissionMode => normalizePermissionMode(rawValue());
  const label = (entry: PermissionMode): string =>
    props.labels?.[entry]?.label ?? t(permissionLabelKey(entry));
  const description = (entry: PermissionMode): string =>
    props.labels?.[entry]?.description ?? t(permissionDescriptionKey(entry));

  const choose = (entry: PermissionMode): void => {
    setOpened(false);
    if (entry === "auto") {
      if (mode() === "auto") return;
      autoConfirm.set(true);
      return;
    }
    if (rawValue() !== "safety") props.onChange("safety", false);
  };
  const confirmAuto = (): void => {
    autoConfirm.set(false);
    props.onChange("auto", true);
  };
  const cancelAuto = (): void => {
    autoConfirm.set(false);
  };

  return (
    <>
      <Tip tip={fullTip(t(permissionDescriptionKey(mode())))} class="min-w-0 shrink-0">
        <Menu
          open={opened()}
          onOpenChange={(event) => {
            if (disabled() && event.open) return;
            setOpened(event.open);
          }}
          placement={props.placement ?? "bottom"}
          align={props.align ?? "start"}
          offset={6}
          margin={8}
          popupClass={`min-w-64 max-w-80 border border-border bg-popover p-1 shadow-md ${round("card")}`}
          trigger={
            <Button
              accessibilityLabel="permission-select"
              hasPopup
              expanded={opened()}
              disabled={disabled()}
              class={TRIGGER(props.compact === true)}
            >
              <Glyph name={permissionIcon(mode())} size={GLYPH_SIZE.badge} tone={permissionTone(mode())} />
              <Text class="text-xs font-medium text-foreground" accessibilityLabel="permission-mode-label">
                {label(mode())}
              </Text>
              <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
            </Button>
          }
        >
          {MODES.map((entry) => {
            const active = (): boolean => mode() === entry;
            return (
              <MenuItem
                accessibilityLabel={`permission-choice ${entry}`}
                accessibilityDescription={description(entry)}
                checked={active()}
                role="menuitemradio"
                class={ITEM(active())}
                onSelect={() => choose(entry)}
              >
                <View class="min-w-0 flex-1 flex-row items-start gap-2">
                  <Glyph name={permissionIcon(entry)} size={GLYPH_SIZE.action} tone={permissionTone(entry)} />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class={`text-xs font-medium ${active() ? "text-primary" : "text-popover-foreground"}`} accessibilityLabel={`permission-choice-label ${entry}`}>
                      {label(entry)}
                    </Text>
                    <Text class="text-xs text-muted-foreground" accessibilityLabel={`permission-choice-desc ${entry}`}>
                      {description(entry)}
                    </Text>
                  </View>
                  {active() ? <Glyph name="Check" size={GLYPH_SIZE.badge} tone="primary" /> : null}
                </View>
              </MenuItem>
            );
          })}
        </Menu>
      </Tip>
      <ConfirmDialog
        open={autoConfirm()}
        accessibilityLabel="permission-auto-confirm-dialog"
        title={t("permission.autoConfirm.title")}
        icon="Zap"
        message={t("permission.autoConfirm.message")}
        messageAccessibilityLabel="permission-auto-confirm-message"
        confirmLabel={t("permission.autoConfirm.confirm")}
        confirmIcon="Zap"
        confirmAccessibilityLabel="permission-auto-confirm"
        cancelLabel={t("common.cancel")}
        cancelAccessibilityLabel="permission-auto-cancel"
        activeWhen={() => autoConfirm()}
        onConfirm={confirmAuto}
        onCancel={cancelAuto}
      />
    </>
  );
}
