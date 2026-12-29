import adaLogo from "../assets/identity/icon.png";
import { effect, platform, token, Image, Text, View } from "nsh";
import { currentWindow, isAvailable, type WindowRef } from "nsh/desktop";
import { Button, TitleBar as NativeTitleBar } from "nsh/base";
import { GLYPH_SIZE, Glyph, type ColorToken } from "../glyph";
import type { IconName } from "../icons";
import { layout, toggleLeft } from "../layout";
import { animated, form, screen, selectedProjectId, selectedTaskId, snapshot, t } from "../store";
import { ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, fullTip, HintBox, IconButton, Tip, round } from "../ui/kit";
import { shortcutLabel } from "../ui/keys";
import { openCommandPalette } from "./CommandPalette";

/**
 * The frameless window's own title bar, as the legacy `TitleBar`: the ADA mark, New project and
 * Settings, and the three round window controls (warning / success / destructive). Dragging and
 * double-click maximize are native (`windowDrag`), and each control is the platform's own window
 * button (`windowControl`). The bar is drawn while the compositor grants client-side decorations
 * (`App` hides it on `ada.window.chrome: server`); on Windows the bar is always drawn and asks
 * the window for `frame: "none"` so no system title bar nor duplicate caption buttons remain. On
 * macOS the bar also shows on `server`, hides the system title bar through the window API and
 * keeps the native traffic lights in place instead of drawing its own controls.
 */

/** Hidden macOS title bar height in points: the app bar's own `h-9` (36 pt) row. */
const MACOS_TITLEBAR_HEIGHT = 36;
/** Native traffic lights are 12 pt tall; keep them vertically centered in the 36 pt bar. */
const MACOS_CONTROLS_HEIGHT = 12;
/** A little more separation from the left edge than the default traffic light inset (target ~24-28). */
const MACOS_CONTROLS_X = 26;
const MACOS_CONTROLS_Y = Math.max(0, Math.round((MACOS_TITLEBAR_HEIGHT - MACOS_CONTROLS_HEIGHT) / 2));

/**
 * The current window on macOS, captured while this component renders (NSH asks for
 * `currentWindow()` in render and keeps the ref). `null` off macOS or where the window API is
 * absent (web, headless), so the bar keeps its platform fallback without throwing.
 */
function macosWindow(): WindowRef | null {
  if (platform.os !== "macos" || !isAvailable) return null;
  try {
    const win = currentWindow();
    return win && typeof win.set === "function" ? win : null;
  } catch {
    return null;
  }
}

/**
 * The current window on Windows, captured while this component renders (NSH asks for
 * `currentWindow()` in render and keeps the ref). `null` off Windows or where the window API is
 * absent (web, headless), so the bar keeps its platform fallback without throwing.
 */
function windowsWindow(): WindowRef | null {
  if (platform.os !== "windows" || !isAvailable) return null;
  try {
    const win = currentWindow();
    return win && typeof win.set === "function" ? win : null;
  } catch {
    return null;
  }
}

/**
 * Asks NSH for a frameless window on Windows (`frame: "none"`): the client fills the whole window
 * while NSH keeps resize, snap, drag and the app's own `windowControl` hit-testing. Best-effort: a
 * host without a real window ignores or rejects the request and the drawn bar still works. The
 * hidden title bar style is not used here: on Windows it draws duplicate caption buttons.
 */
function undecorateWindowsWindow(win: WindowRef): void {
  try {
    win.set({ frame: "none" });
  } catch {
    // Off desktop hosts there is no system frame to change.
  }
}

/**
 * Turns on the hidden macOS title bar so `NativeTitleBar` spans the top edge, pads clear of the
 * system controls and lets the native traffic lights sit in the row. `controlsOffset` adds a little
 * breathing room on the left and keeps them vertically centered in the 36 pt row. Best-effort: a host
 * without a real window ignores or rejects the request and the drawn bar still works.
 */
function hideMacosTitleBar(win: WindowRef): void {
  try {
    win.set({
      titleBar: {
        style: "hidden",
        height: MACOS_TITLEBAR_HEIGHT,
        controlsOffset: { x: MACOS_CONTROLS_X, y: MACOS_CONTROLS_Y },
      },
    });
  } catch {
    // Off desktop hosts there is no system frame to change.
  }
}

/**
 * One round window control, as the legacy's: a 14 px dot in the control's tone (the legacy's
 * `bg-warning`, `bg-success` and `bg-destructive`), brighter while the pointer is over it, and its
 * glyph visible muted at rest and brighter on hover (`opacity-60 group-hover:opacity-100`). The
 * dot is the target; the glyph never says what the control does, the tooltip and the accessible
 * label do.
 */
function Control(props: { label: string; hint: string; icon: IconName; size: number; windowControl: "minimize" | "maximize" | "close"; tone: ColorToken }) {
  return (
    <Tip tip={<HintBox text={props.hint} />}>
      <Button
        accessibilityLabel={props.label}
        desktop={{ windowControl: props.windowControl }}
        hitSlop={6}
        class={`group size-3.5 items-center justify-center rounded-full focus:ring-2 focus:ring-ring/60 ${animated() ? "transition-colors" : ""}`}
        // The legacy `hover:brightness-110 transition-[filter,transform] duration-150`.
        style={animated()
          ? { backgroundColor: token(props.tone), filter: "brightness(1)", transitionProperty: "filter", transitionDuration: 150 }
          : { backgroundColor: token(props.tone), filter: "brightness(1)" }}
        hoverStyle={{ filter: "brightness(1.1)" }}
      >
        <View
          class={`items-center justify-center opacity-60 group-hover:opacity-100 ${animated() ? "transition-opacity" : ""}`}
          style={animated() ? { transitionDuration: 150 } : undefined}
        >
          <Glyph name={props.icon} size={props.size} color="background" />
        </View>
      </Button>
    </Tip>
  );
}

export function TitleBar() {
  const macos = platform.os === "macos";
  const macWindow = macos ? macosWindow() : null;
  const winWindow = platform.os === "windows" ? windowsWindow() : null;
  effect(() => {
    if (macWindow) hideMacosTitleBar(macWindow);
    if (winWindow) undecorateWindowsWindow(winWindow);
  });
  const activeProject = () => snapshot().projects.find((p) => p.id === selectedProjectId());
  const activeTask = () => snapshot().tasks.find((item) => item.id === selectedTaskId());
  const taskLabel = (): string => {
    const item = activeTask();
    if (!item) return "";
    return item.title || item.request.split("\n")[0].slice(0, 60) || item.id;
  };
  const creatingProject = (): boolean => screen() === "projects" && form()?.kind === "project" && form()?.mode === "create";
  const inProjectsWorkspace = (): boolean => screen() === "projects" || screen() === "tasks" || screen() === "task";
  const showProjectCrumb = (): boolean =>
    !creatingProject() && inProjectsWorkspace() && activeProject() !== undefined;
  const showTaskCrumb = (): boolean => screen() === "task" && taskLabel() !== "";
  const rootCrumb = (): string => {
    const current = screen();
    if (current === "studio" || current === "explore") return t("ux.v2.nav.studio");
    if (current === "settings") return t("nav.settings");
    return t("nav.projects");
  };
  const rootHasChild = (): boolean => inProjectsWorkspace() && (creatingProject() || showProjectCrumb());

  return (
    <NativeTitleBar
      accessibilityLabel="titlebar"
      desktop={{ windowDrag: true }}
      // The legacy `select-none`: nothing in the bar is text the person selects by dragging it.
      style={{ userSelect: "none" }}
      // macOS hides the system title bar: the row starts at the window's top edge so the native
      // traffic lights (centered in the 36 pt titlebar height) line up with the bar's own center.
      // No horizontal padding here: `TitleBar` owns the inset that clears the system controls, so
      // the bar's own 12 pt padding lives on the inner row and applies after that inset.
      class={`${macos ? "mx-2" : "m-2"} mb-0 h-9 shrink-0 flex-row items-center rounded-(--radius) border border-border/80 bg-secondary`}
    >
      <View class="min-w-0 flex-1 flex-row items-center gap-2 px-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-1.5 overflow-hidden">
          <IconButton
            icon={layout().leftCollapsed ? "PanelLeftOpen" : "PanelLeftClose"}
            label="titlebar-sidebar-toggle"
            hint={layout().leftCollapsed ? t("title.openLeft") : t("title.closeLeft")}
            size={GLYPH_SIZE.action}
            onPress={toggleLeft}
          />
          <Image accessibilityLabel="titlebar-mark" src={adaLogo} class="size-5 shrink-0 rounded-full" />
          <Text class="shrink-0 text-xs font-semibold tracking-tight text-foreground">ADA</Text>
          <Glyph name="ChevronRight" size={12} tone="neutral" />
          <Text class={`line-clamp-1 min-w-0 text-xs ${rootHasChild() ? "shrink-0 text-muted-foreground" : "font-medium text-foreground"}`}>
            {rootCrumb()}
          </Text>
          {creatingProject() ? (
            <>
              <Glyph name="ChevronRight" size={12} tone="neutral" />
              <Text class="line-clamp-1 min-w-0 text-xs font-medium text-foreground">{t("nav.newProject")}</Text>
            </>
          ) : null}
          {showProjectCrumb() ? (
            <>
              <Glyph name="ChevronRight" size={12} tone="neutral" />
              <Tip tip={fullTip(activeProject()!.name)} class="min-w-0">
                <Text class={`line-clamp-1 min-w-0 max-w-48 text-xs ${showTaskCrumb() ? "text-muted-foreground" : "font-medium text-foreground"}`}>
                  {activeProject()!.name}
                </Text>
              </Tip>
            </>
          ) : null}
          {showTaskCrumb() ? (
            <>
              <Glyph name="ChevronRight" size={12} tone="neutral" />
              <Tip tip={fullTip(taskLabel())} class="min-w-0">
                <Text class="line-clamp-1 min-w-0 max-w-60 text-xs font-medium text-foreground">{taskLabel()}</Text>
              </Tip>
            </>
          ) : null}
        </View>
        <ActionToolbar accessibilityLabel="titlebar-actions" class="ms-auto shrink-0 flex-row items-center gap-1">
          <ActionToolbarGroup accessibilityLabel="titlebar-navigation" class="flex-row items-center gap-1">
            <Tip tip={<HintBox text={t("nav.search")} />}>
              <Button
                accessibilityLabel="titlebar-command-palette"
                onPress={openCommandPalette}
                class={`h-6 flex-row items-center gap-1.5 border border-border/70 bg-background/60 px-2 hover:bg-accent ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
              >
                <Glyph name="Search" size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="font-mono text-xs text-muted-foreground">{shortcutLabel({ mod: true, key: "k" })}</Text>
              </Button>
            </Tip>
          </ActionToolbarGroup>
          {macos ? null : (
            <>
              <ActionToolbarSeparator class="mx-1.5 h-4 w-px bg-border/80" />
              <ActionToolbarGroup accessibilityLabel="titlebar-window-controls" class="flex-row items-center gap-1.5">
                {/* The legacy's own glyph sizes: a 9 px minus, a 7 px square and a 9 px cross in 14 px dots. */}
                <Control label="window-minimize" hint={t("title.minimize")} icon="Minus" size={9} windowControl="minimize" tone="warning" />
                <Control label="window-maximize" hint={t("title.maximize")} icon="Square" size={7} windowControl="maximize" tone="success" />
                <Control label="window-close" hint={t("title.close")} icon="X" size={9} windowControl="close" tone="destructive" />
              </ActionToolbarGroup>
            </>
          )}
        </ActionToolbar>
      </View>
    </NativeTitleBar>
  );
}
