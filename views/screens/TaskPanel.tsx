import { Text, View, effect, signal, untracked, type ViewRef } from "nsh";
import { Button } from "nsh/base";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../glyph";
import { bodyFor, panelFace } from "../panel-defs";
import { closePanel, panelError, panelState } from "../panels";
import { animated, t } from "../store";
import { Browser } from "./panels/Browser";
import { Terminal } from "./panels/Terminal";
import { HintBox, Tip, round } from "../ui/kit";

/** The panels whose body stays mounted (hidden) after the first visit: browser and terminal sessions. */
const RETAINED_IDS = ["browser", "terminal"] as const;
type RetainedId = (typeof RETAINED_IDS)[number];

export let dockView: ViewRef;

export function TaskPanel() {
  const retained = signal<ReadonlySet<RetainedId>>(new Set());
  const active = () => panelState().active;
  const nonRetained = (): boolean => {
    const current = active();
    return current !== null && current !== "browser" && current !== "terminal";
  };
  const mounted = (id: RetainedId): boolean => retained().has(id) || active() === id;

  effect(() => {
    const current = panelState().active;
    if (current === "browser" || current === "terminal") {
      untracked(() => {
        if (retained().has(current)) return;
        retained.set(new Set([...retained(), current]));
      });
    }
  });

  const face = () => panelFace(active());
  const headerShown = (): boolean => active() !== null;
  const errorShown = (): boolean => active() !== null && panelError() !== null;
  const bodyLayer = (id: RetainedId): "flex" | "none" => (active() === id ? "flex" : "none");

  return (
    // The native group sets the width; this card fills it with the open panel's body. The
    // same classes as the sidebar (including `min-w-0`): the panel is a clipping box, and none of
    // its content may paint outside the divider.
    <View
      ref={(view) => { dockView = view; }}
      accessibilityLabel="right-panel"
      class={`h-full w-full min-h-0 min-w-0 shrink-0 flex-col overflow-hidden bg-card ${active() !== null ? "rounded-(--radius) border border-border/80" : ""}`}
    >
      <View
        class="shrink-0 flex-row items-center gap-2 border-b border-border px-3 py-2"
        style={{ display: headerShown() ? "flex" : "none" }}
        accessibilityLabel={headerShown() ? "panel-header" : undefined}
      >
        <GlyphTile name={face()?.icon ?? "Globe"} tone={face()?.tone} small />
        <Text class="line-clamp-1 min-w-0 flex-1 text-sm font-medium text-foreground" accessibilityLabel={headerShown() ? "panel-title" : undefined}>
          {face()?.title ?? ""}
        </Text>
        <Tip tip={<HintBox text={t("common.close")} />}>
          <Button
            accessibilityLabel={headerShown() ? "panel-close" : undefined}
            onPress={closePanel}
            class={`size-7 items-center justify-center hover:bg-accent focus:ring-2 focus:ring-ring/30 ${animated() ? "transition-colors" : ""} ${round("control")}`}
          >
            <Glyph name="X" size={GLYPH_SIZE.nav} color="foreground" />
          </Button>
        </Tip>
      </View>
      <View style={{ display: errorShown() ? "flex" : "none" }}>
        {errorShown() ? (
          <Text class="px-3 py-1 text-xs text-destructive" accessibilityLabel="panel-error">
            {panelError() ?? ""}
          </Text>
        ) : null}
      </View>
      <View
        class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
        accessibilityLabel={active() !== null ? "panel-body" : undefined}
      >
        <View
          style={{ display: nonRetained() ? "flex" : "none" }}
          class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
        >
          {nonRetained() ? bodyFor(active()) : null}
        </View>
        {RETAINED_IDS.map((id) => (
          <View
            style={{ display: bodyLayer(id) }}
            class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
          >
            {mounted(id) ? (id === "browser" ? <Browser /> : <Terminal />) : null}
          </View>
        ))}
      </View>
    </View>
  );
}
