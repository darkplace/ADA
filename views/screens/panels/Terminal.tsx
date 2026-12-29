import { Text, View, cleanup, effect, host, untracked, windowSize, type ViewRef } from "nsh";
import { Tab, Tabs, Terminal as NativeTerminal, type TerminalRef } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { layout } from "../../layout";
import { panelState } from "../../panels";
import {
  activeTerminal,
  addTerminalTab,
  clearTerminal,
  closeTerminalTab,
  registerTerminalRef,
  resizeTerminal,
  restartTerminal,
  selectTerminalTab,
  sendTerminal,
  startTerminal,
  terminalOf,
  terminalTabs,
  type TerminalState,
} from "../../terminal";
import { animated, t } from "../../store";
import { terminalStack } from "../../ui/fonts";
import { ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, IconButton, Tip, fill, fullTip, round } from "../../ui/kit";

/** The legacy footer's `title · cwd`: the shell's file name and the folder it started in. */
function footerInfo(state: TerminalState): string {
  const title = state.shell.split(/[\\/]/).filter((part) => part !== "").pop() ?? "";
  const info = [title, state.cwd].filter((part) => part !== "").join(" · ");
  if (info !== "") return info;
  return state.running ? t("integrations.local.state.starting") : "";
}

function TerminalTabBar() {
  return (
    <View class="shrink-0 flex-row items-center gap-1 border-b border-border px-1.5 py-1" accessibilityLabel="terminal-tabs">
      <Tabs
        indicatorClass="bottom-0 h-0.5 rounded-full bg-primary"
        class="min-w-0 flex-1 flex-row flex-nowrap items-center gap-1 overflow-hidden"
      >
        {terminalTabs().map((tab, index) => {
          const selected = () => activeTerminal() === tab.id;
          const label = tab.title || String(index + 1);
          return (
            <View class="min-w-0 flex-row items-center gap-0.5">
              <Tip tip={fullTip(label)} class="min-w-0 shrink">
                <Tab
                  accessibilityLabel={`terminal-tab-${tab.id}`}
                  selected={selected()}
                  onPress={() => selectTerminalTab(tab.id)}
                  class={`min-w-0 max-w-40 flex-row items-center gap-1.5 px-1.5 py-1 hover:bg-accent/60 active:bg-accent ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("control")}`}
                >
                  <Glyph name="SquareTerminal" size={GLYPH_SIZE.badge} tone={selected() ? "success" : "neutral"} />
                  <Text class={selected() ? "line-clamp-1 min-w-0 text-xs text-foreground" : "line-clamp-1 min-w-0 text-xs text-muted-foreground"}>
                    {label}
                  </Text>
                </Tab>
              </Tip>
              <IconButton
                icon="X"
                label={`terminal-tab-close-${tab.id}`}
                hint={t("panel.closeTab")}
                size={GLYPH_SIZE.mark}
                onPress={() => closeTerminalTab(tab.id)}
              />
            </View>
          );
        })}
      </Tabs>
      <IconButton
        icon="Plus"
        label="terminal-new-tab"
        hint={t("panel.newTab")}
        size={GLYPH_SIZE.action}
        onPress={() => addTerminalTab()}
      />
    </View>
  );
}

/**
 * Persistent shells on PTYs rendered with `nsh/base`'s native `<Terminal>`, one tab per session,
 * with a `border-t` footer showing `title · cwd` and quick clear/reload actions.
 */
export function Terminal() {
  return (
    <View class="min-h-0 min-w-0 w-full flex-1 overflow-hidden bg-background" accessibilityLabel="panel-body-terminal">
      <TerminalBody />
    </View>
  );
}

function TerminalBody() {
  const id = () => activeTerminal();
  const state = () => terminalOf(id());
  let body: ViewRef | undefined;
  let term: TerminalRef | null = null;
  let boundNode: TerminalRef | null = null;
  let boundId: string | null = null;
  let disposed = false;
  let generation = 0;
  let reported = "";
  let timer: ReturnType<typeof setTimeout> | undefined;

  const unbind = () => {
    if (boundId !== null) registerTerminalRef(boundId, null);
    boundId = null;
    boundNode = null;
  };
  const bind = () => {
    const current = id();
    if (term === null) return;
    if (boundNode === term && boundId === current) return;
    if (boundId !== null) registerTerminalRef(boundId, null);
    boundNode = term;
    boundId = current;
    registerTerminalRef(current, term);
  };

  // One native `<Terminal>` is reused across tabs: when the active tab changes, reset and replay its raw tail.
  effect(() => {
    id();
    untracked(bind);
  });

  const report = () => {
    const current = activeTerminal();
    const visible = panelState().active === "terminal";
    const ticket = ++generation;
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(async () => {
      if (disposed || ticket !== generation) return;
      if (!visible) {
        const rect = { taskId: current, visible: false };
        const key = JSON.stringify(rect);
        if (key !== reported) {
          reported = key;
          try {
            host.post("ada.terminal.rect", rect);
          } catch {
            // No host: geometry stays local.
          }
        }
        return;
      }
      const measured = await body?.measure();
      if (disposed || ticket !== generation || !measured) return;
      const rect = { taskId: current, ...measured };
      const key = JSON.stringify(rect);
      if (key !== reported) {
        reported = key;
        try {
          host.post("ada.terminal.rect", rect);
        } catch {
          // No host: geometry stays local.
        }
      }
    }, 0);
  };

  effect(() => {
    activeTerminal();
    panelState().active;
    layout();
    windowSize();
    report();
  });

  // Continue an existing shell on remount or tab switch; only start when there is none running.
  effect(() => {
    const current = activeTerminal();
    const visible = panelState().active === "terminal";
    untracked(() => {
      if (visible && current !== "" && !terminalOf(current).running) startTerminal(current);
    });
  });

  cleanup(() => {
    disposed = true;
    generation++;
    if (timer !== undefined) clearTimeout(timer);
    unbind();
    term = null;
  });

  return (
    <View class="min-h-0 min-w-0 flex-1 overflow-hidden bg-background">
      <TerminalTabBar />
      {state().error === null ? null : (
        <Text class="p-3 text-xs text-destructive" accessibilityLabel="terminal-error">
          {fill(t("panel.terminalError"), { error: state().error ?? "" })}
        </Text>
      )}
      <View
        ref={(node) => {
          body = node;
          report();
        }}
        onLayout={report}
        class="min-h-0 min-w-0 flex-1 overflow-hidden"
      >
        <NativeTerminal
          accessibilityLabel="terminal-output"
          class="min-h-0 min-w-0 h-full w-full flex-1 bg-background p-1"
          scrollback={2000}
          fontFamily={terminalStack()}
          fontSize={13}
          lineHeight={18}
          cursorClass="bg-foreground/70"
          ref={(node) => {
            term = node;
            bind();
          }}
          onData={(e) => {
            sendTerminal(id(), e.data);
          }}
          onResize={(e) => {
            resizeTerminal(id(), e.cols, e.rows);
          }}
        />
      </View>
      <ActionToolbar class="flex-row items-center gap-2 border-t border-border/80 bg-card/40 px-2.5 py-1">
        <Text class="line-clamp-1 min-w-0 flex-1 font-mono text-xs text-muted-foreground" accessibilityLabel="terminal-cwd">
          {footerInfo(state())}
        </Text>
        <ActionToolbarGroup class="shrink-0 flex-row items-center gap-1">
          <IconButton
            icon="Eraser"
            label="terminal-clear"
            hint={t("trace.clear")}
            size={GLYPH_SIZE.action}
            onPress={() => clearTerminal(id())}
          />
          <IconButton
            icon="RotateCw"
            label="terminal-restart"
            hint={t("panel.reload")}
            size={GLYPH_SIZE.action}
            onPress={() => restartTerminal(id())}
          />
        </ActionToolbarGroup>
      </ActionToolbar>
    </View>
  );
}
