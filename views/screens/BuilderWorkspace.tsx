import { Text, View } from "nsh";
import { closeBuilderWorkspace } from "../builder-workspace";
import { GLYPH_SIZE, GlyphTile } from "../glyph";
import { t } from "../store";
import { IconButton } from "../ui/kit";
import { BuilderView } from "./panels/Builder";

/**
 * The Builder's wide workspace: a main-area surface opened from the project's Builder card or
 * the compact Builder header. It replaces the current screen while open and leaves it untouched
 * underneath; the dock's `builder` panel stays available in compact form.
 */
export function BuilderWorkspace() {
  return (
    <View
      class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-(--radius) border border-border/80 bg-card/40"
      accessibilityLabel="builder-workspace"
    >
      <View class="shrink-0 flex-row items-center gap-2.5 border-b border-border/60 px-4 py-3" accessibilityLabel="builder-workspace-header">
        <GlyphTile name="Hammer" tone="primary" small />
        <Text class="line-clamp-1 min-w-0 flex-1 text-base font-semibold tracking-tight text-foreground" accessibilityLabel="builder-workspace-title">
          {t("settings.tab.builder")}
        </Text>
        <IconButton icon="X" label="builder-workspace-close" hint={t("common.close")} size={GLYPH_SIZE.section} onPress={closeBuilderWorkspace} />
      </View>
      <BuilderView wide />
    </View>
  );
}
