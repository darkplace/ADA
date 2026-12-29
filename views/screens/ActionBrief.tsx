import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { t } from "../store";
import { DISABLED, FOCUS, Tip, fullTip, round } from "../ui/kit";
import { goalLabel } from "./labels";
import type { BoosterInfo } from "./TargetEditor";

/**
 * Action brief shared between NewProject summary and ProjectView sidebar:
 * what the goal does, how the specialist runs it, and the plugins that boost it.
 */
export function ActionBrief(props: {
  goal: string;
  boosters: readonly BoosterInfo[];
  onOpenPlugin?: (plugin: BoosterInfo) => void;
}) {
  const g = () => props.goal;
  const desc = () => {
    const key = `gd.${g()}`;
    const text = t(key);
    return text === key ? goalLabel(g()) : text;
  };
  return (
    <View class="gap-3">
      <Text class="text-xs leading-relaxed text-foreground">{desc()}</Text>
      <View class="gap-1">
        <Text class="text-xs font-medium tracking-wider text-muted-foreground uppercase">{t("np.action.runs")}</Text>
        <Text class="text-xs leading-relaxed text-muted-foreground">
          {t("np.action.specialist")}
        </Text>
      </View>
      <View class="gap-1.5">
        <Text class="text-xs font-medium tracking-wider text-muted-foreground uppercase">{t("np.action.boosts")}</Text>
        {props.boosters.length > 0 ? (
          <View class="flex-row flex-wrap gap-1.5">
            {props.boosters.map((plugin) =>
              props.onOpenPlugin ? (
                <Tip tip={fullTip(plugin.description || plugin.name)}>
                  <Button
                    accessibilityLabel={`booster ${plugin.id}`}
                    onPress={() => props.onOpenPlugin?.(plugin)}
                    class={`h-7 flex-row items-center gap-1.5 border border-border/80 bg-card px-2 hover:bg-accent/60 ${round("control")} ${FOCUS} ${DISABLED}`}
                  >
                    <Glyph name="Plug" size={GLYPH_SIZE.badge} tone="primary" />
                    <Text class="text-xs font-medium text-foreground">{plugin.name}</Text>
                    <Text class="text-xs text-muted-foreground">{plugin.version}</Text>
                  </Button>
                </Tip>
              ) : (
                <View class={`flex-row items-center gap-1.5 border border-border/80 bg-card px-2 py-1 ${round("control")}`}>
                  <Glyph name="Plug" size={GLYPH_SIZE.badge} tone="primary" />
                  <Text class="text-xs font-medium text-foreground">{plugin.name}</Text>
                  <Text class="text-xs text-muted-foreground">{plugin.version}</Text>
                </View>
              ),
            )}
          </View>
        ) : (
          <Text class="text-xs leading-relaxed text-muted-foreground">{t("np.action.noBoosts")}</Text>
        )}
      </View>
    </View>
  );
}
