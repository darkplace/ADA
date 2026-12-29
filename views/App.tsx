import { mount, platform, View, type ViewRef } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { connectBuilderBackend } from "./builder-backend";
import { connectBuilderMedia } from "./builder-media";
import { builderWorkspaceOpen } from "./builder-workspace";
import { BuilderWorkspace } from "./screens/BuilderWorkspace";
import { cancelChat, connectChat, isTurning } from "./chat";
import { connectFsOpen } from "./fsopen";
import { connectSettingsExport } from "./settings-export";
import { openComposerModelPicker } from "./screens/chat/Composer";
import { connectOpenUI } from "./screens/chat/openui-state";
import { connectPluginPanels } from "./plugin-panels";
import { connectPlugins } from "./plugins";
import { connectPanels, COLLAPSED_RAIL_WIDTH, PANEL_MAX_WIDTH, PANEL_MIN_WIDTH, panelState, setPanelWidth, togglePanel } from "./panels";
import { connectPlay } from "./play";
import { connectGenerate } from "./generate";
import { connectTranscribe } from "./transcribe";
import { connectPaidMedia } from "./paid-media";
import { connectLibrary } from "./library";
import { connectNewProject } from "./newproject";
import { connectProjectSpec, connectTemplateLibraryIo } from "./projectview";
import { connectNeedsYou } from "./needs-you";
import { connectRender } from "./render";
import { connectSculta } from "./sculta";
import { connectRecipe } from "./recipe";
import { connectSlicePreview } from "./slice-preview";
import { connectTray } from "./tray";
import { connectNotifications } from "./notifications";
import { connectUpdates } from "./updates";
import { connectSystemProbes, connectUsageProbes } from "./system-probes";
import { connectExploreThumbs } from "./explore-thumbs";
import { Studio } from "./screens/Studio";
import { connectNotesExport } from "./screens/panels/Notes";
import { connectViewer } from "./screens/panels/Viewer";
import { connectAssetsProbes, connectJevProbe } from "./screens/settings/BuilderEngines";
import { connectBrandGlyphs } from "./ui/brand-glyphs";
import { focusProjectComposer, Projects } from "./screens/Projects";
import { CommandPalette, toggleCommandPalette } from "./screens/CommandPalette";
import { Settings } from "./screens/Settings";
import { Setup } from "./screens/Setup";
import { DockRail } from "./screens/DockRail";
import { Sidebar } from "./screens/Sidebar";
import { TaskPanel } from "./screens/TaskPanel";
import { TaskTabs } from "./screens/TaskTabs";
import { DeleteDialog, TaskView } from "./screens/TaskView";
import { Tasks } from "./screens/Tasks";
import { TitleBar } from "./screens/TitleBar";
import { connectAppTray, appWindow } from "./app-tray";
import { connectWindowBridge } from "./window-bridge";
import { applyStartupWindowMode } from "./window-startup";
import { tailwindThemeForFontSize, uiFontSize } from "./ui/appearance";
import { compact, connectHost, lang, registerShortcutHandlers, screen, selectedTaskId, settingNum, t, windowDecorations } from "./store";
import { CHAT_MIN, DOCK_RAIL_WIDTH, LEFT_MAX_WIDTH, LEFT_MIN_WIDTH, LEFT_RAIL_WIDTH, layout, layoutViewport, setLeftWidth, toggleLeft } from "./layout";

import { connectSessions } from "./sessions";
import { connectSetup, setupOpen } from "./setup";
import { connectTerminal } from "./terminal";
import { connectUiKit } from "./ui-kit";
import { PromptStudio } from "./screens/PromptStudio";
import { AssetStudioDialog } from "./screens/UiKitPreview";
import { AppToasts } from "./ui/overlays";
import { ProjectIdentityDialog } from "./ui/project-identity";
import { connectWorkspaceKeys } from "./workspace";
import { connectWave4 } from "./wave4";

export let mainView: ViewRef;

/** Windows always shows the bar (the window asks NSH for `frame: "none"`); on Linux the
 * compositor's own title bar hides ours (`ada.window.chrome: server`); on macOS the bar stays and
 * asks the window for the hidden system title bar instead. */
const showTitleBar = (): boolean =>
  platform.os === "windows" || windowDecorations() !== "server" || platform.os === "macos";

/** The dock column is the open panel's body; the rail beside it is rendered in `DockRail`. */
const dockOpen = (): boolean => panelState().active !== null;
/** The page padding and inter-surface gap: 8px uniform framing aligned with the design contract. */
const gutter = (): number => 8;
/** The panels' room: the viewport less outer gutters, the rail gap, and `DockRail`'s 48 px width. */
const groupWidth = (): number => Math.max(0, layoutViewport() - 3 * gutter() - DOCK_RAIL_WIDTH);
/**
 * The dock's smallest width the shell stores (`ada-app/src/panel.rs`), wider than the range the
 * view's handle clamps to. The centre's floor is measured from it: the shell can never leave the
 * dock smaller, so this is the most the centre can ever get when the window is too narrow.
 */
const DOCK_FLOOR = 320;
/**
 * The chat keeps `CHAT_MIN` while the window allows it. When the window cannot hold it even with
 * the dock at its floor, the room left is the sensible minimum. The floor is measured from the
 * dock's floor, never from the dock as it is drawn: measuring the dock's current width lowered the
 * floor as the dock grew, so a strangled centre could never grow back.
 */
const centerFloor = (): number => {
  const doc = layout();
  const left = doc.leftCollapsed ? LEFT_RAIL_WIDTH : doc.leftWidth;
  const room = groupWidth() - left - (dockOpen() ? DOCK_FLOOR : 0);
  return Math.max(0, Math.min(CHAT_MIN + 2 * gutter(), room));
};
/**
 * The handle's 2px indicator: it is invisible at rest and the primary bar only while the pointer
 * holds its band at the divider. A bar painted while dragged (`group-active:`) follows the pointer
 * past the panel's limit and is left crossing the centre's content, which is the line that only
 * the dock's divider showed.
 */
const handleMark = (locked: boolean): string =>
  locked ? "w-[2px] bg-transparent" : "w-[2px] rounded-full bg-border/70 group-hover:bg-primary group-active:bg-primary";
/** The grip shown on the divider band while hovered or dragged, so the resize handle is discoverable. */
const handleThumb = (locked: boolean): string =>
  locked ? "opacity-0" : "h-5 w-[3px] rounded-full bg-muted-foreground opacity-0 transition-opacity group-hover:opacity-60 group-active:opacity-80";

/**
 * The widths the group is asked for, and the ranges its handles clamp to. Every value here is one
 * the group can actually lay out: a drawn width never sits outside its own `minSize`/`maxSize`.
 * The sidebar already behaved that way (its stored width is always inside the room the centre
 * leaves); the dock did not, and a panel whose `size` is beyond its `maxSize` snaps on the first
 * pixel of a drag instead of following the pointer.
 */
const panelSizes = () => {
  const doc = layout();
  const room = groupWidth();
  const floor = centerFloor();
  const wantedLeft = doc.leftCollapsed ? LEFT_RAIL_WIDTH : doc.leftWidth;
  // The widest dock that still leaves the centre its floor: the same limit the shell's fit uses.
  const dockMax = dockOpen()
    ? Math.max(PANEL_MIN_WIDTH, Math.min(PANEL_MAX_WIDTH, room - (doc.leftCollapsed ? LEFT_RAIL_WIDTH : doc.leftWidth) - floor))
    : COLLAPSED_RAIL_WIDTH;
  // What is drawn stays within its range: a stored width above the maximum is clamped here,
  // as in the shell's fit, instead of asking the group for a panel wider than its own `maxSize`.
  const dock = dockOpen()
    ? Math.min(dockMax, Math.max(PANEL_MIN_WIDTH, doc.rightWidth))
    : COLLAPSED_RAIL_WIDTH;
  const leftMax = doc.leftCollapsed
    ? LEFT_RAIL_WIDTH
    : Math.max(LEFT_MIN_WIDTH, Math.min(LEFT_MAX_WIDTH, room - dock - floor));
  const left = doc.leftCollapsed ? LEFT_RAIL_WIDTH : Math.min(leftMax, Math.max(LEFT_MIN_WIDTH, wantedLeft));
  return {
    left,
    leftMin: doc.leftCollapsed ? LEFT_RAIL_WIDTH : Math.min(LEFT_MIN_WIDTH, leftMax),
    leftMax,
    dock,
    dockMin: dockOpen() ? Math.min(PANEL_MIN_WIDTH, dockMax) : COLLAPSED_RAIL_WIDTH,
    dockMax,
  };
};

function MainWorkspace() {
  return (
    <View class="h-full w-full min-h-0 min-w-0 overflow-hidden px-2">
      <View class="h-full w-full min-h-0 min-w-0 flex-col gap-2 overflow-hidden" accessibilityLabel="main" ref={(view) => { mainView = view; }}>
        <TaskTabs />
        {builderWorkspaceOpen() ? <BuilderWorkspace /> : (
          <>
            {screen() === "studio" || screen() === "explore" ? <Studio /> : null}
            {screen() === "projects" ? <Projects /> : null}
            {screen() === "tasks" ? <Tasks /> : null}
            {screen() === "task" ? <TaskView /> : null}
            {screen() === "settings" ? <Settings /> : null}
          </>
        )}
      </View>
    </View>
  );
}

/**
 * The three columns, resized by the native group's handles: the sidebar and the dock keep their
 * stored widths, the chat takes what is left. The collapsed sidebar and the closed dock are the
 * same panel at rail width, and their group is `disabled`, so no drag is left with nothing to move.
 */
function Shell() {
  return (
    <View class="min-h-0 w-full flex-1 overflow-hidden">
      <View class="min-h-0 h-full w-full flex-1 flex-row gap-2 overflow-hidden p-2">
        <ResizablePanelGroup
          axis="horizontal"
          disabled={layout().leftCollapsed}
          class="min-h-0 min-w-0 h-full flex-1"
          // A collapsed rail does not drag: its band does not show the drag indicator.
          handleClass={handleMark(layout().leftCollapsed)}
          handleThumbClass={handleThumb(layout().leftCollapsed)}
          handleAccessibilityLabel={t("panel.resizeProjects")}
        >
          <ResizablePanel
            class="min-h-0 min-w-0 overflow-hidden"
            size={panelSizes().left}
            minSize={panelSizes().leftMin}
            maxSize={panelSizes().leftMax}
            onResize={({ size }) => setLeftWidth(size)}
          >
            <Sidebar />
          </ResizablePanel>
          <ResizablePanel class="min-h-0 min-w-0 overflow-hidden" minSize={centerFloor() + panelSizes().dock}>
            <ResizablePanelGroup
              axis="horizontal"
              disabled={!dockOpen()}
              class="h-full w-full min-h-0 min-w-0 overflow-hidden"
              handleClass={handleMark(!dockOpen())}
              handleThumbClass={handleThumb(!dockOpen())}
              handleAccessibilityLabel={t("panel.resizeTask")}
            >
              <ResizablePanel class="min-h-0 min-w-0 overflow-hidden" minSize={centerFloor()}>
                <MainWorkspace />
              </ResizablePanel>
              <ResizablePanel
                class="min-h-0 min-w-0 overflow-hidden"
                size={panelSizes().dock}
                minSize={panelSizes().dockMin}
                maxSize={panelSizes().dockMax}
                onResize={({ size }) => setPanelWidth(size)}
              >
                <TaskPanel />
              </ResizablePanel>
            </ResizablePanelGroup>
          </ResizablePanel>
        </ResizablePanelGroup>
        <DockRail />
      </View>
      <DeleteDialog />
    </View>
  );
}

function App() {
  registerShortcutHandlers({
    toggleSidebar: toggleLeft,
    toggleDock: togglePanel,
    focusSearch: toggleCommandPalette,
    focusNewTask: focusProjectComposer,
    stopTurn: () => {
      const id = selectedTaskId();
      if (screen() === "task" && id !== null && isTurning(id)) cancelChat(id);
    },
    openModelPicker: openComposerModelPicker,
  });
  connectHost();
  connectBrandGlyphs();
  connectWorkspaceKeys();
  connectChat();
  connectNeedsYou();
  connectOpenUI();
  connectFsOpen();
  connectSettingsExport();
  connectNotesExport();
  connectViewer();
  connectExploreThumbs();
  connectRecipe();
  connectSlicePreview();
  connectBuilderBackend();
  connectBuilderMedia();
  connectAssetsProbes();
  connectJevProbe();
  connectPlay();
  connectTerminal();
  connectSessions();
  connectPanels();
  connectPluginPanels();
  connectPlugins();
  connectGenerate();
  connectTranscribe();
  connectPaidMedia();
  connectRender();
  connectSculta();
  connectLibrary();
  connectNewProject();
  connectTemplateLibraryIo();
  connectProjectSpec();
  connectTray();
  connectNotifications();
  connectUpdates();
  connectSystemProbes();
  connectUsageProbes();
  connectSetup();
  connectUiKit();
  connectWave4();
  const mainWindow = appWindow();
  connectWindowBridge(mainWindow);
  connectAppTray(mainWindow);
  applyStartupWindowMode();
  // The runtime Tailwind theme maps `text-xs`…`text-9xl`; its `fontSize` map is the live
  // interface size (`ui/appearance.ts` explains why `setTheme`'s tokens and `fontScale` cannot).
  const appearance = {
    get tailwindTheme() {
      return tailwindThemeForFontSize(uiFontSize(settingNum("uiFontSize")));
    },
  };
  return (
    // Arabic mirrors the whole layout.
    <View
      {...appearance}
      style={{ direction: lang() === "ar" ? "rtl" : "ltr" }}
      class="h-full min-h-0 w-full flex-1 flex-col overflow-hidden bg-background font-sans text-foreground"
    >
      {/* Windows always shows its own bar (frameless window); Linux hides ours when the compositor keeps its own; macOS keeps it over the hidden system bar. */}
      {showTitleBar() ? <TitleBar /> : null}
      {/* The bar above spans the window; `DockRail` sits inline inside `Shell` with no floating reserve. */}
      <View class="min-h-0 w-full flex-1 overflow-hidden">
        {setupOpen() ? (
          <View class={`min-h-0 w-full flex-1 overflow-hidden ${compact() ? "p-2" : "p-3"}`}>
            <Setup />
          </View>
        ) : (
          <Shell />
        )}
      </View>
      <CommandPalette />
      <AssetStudioDialog />
      <PromptStudio />
      <ProjectIdentityDialog />
      <AppToasts />
    </View>
  );
}

mount(App);
