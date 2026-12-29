import { Text, View, effect, untracked } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { refreshWorkflows, workflowEngine } from "../generate";
import { GLYPH_SIZE, Glyph } from "../glyph";
import type { IconName } from "../icons";
import { library, refreshLibrary } from "../library";
import { refreshProviders } from "../paid-media";
import { animated, selectedProject as currentProject, openStudio, studioSection, t } from "../store";
import type { StudioSection } from "../types";
import { syncUiKitProjectAssets } from "../ui-kit";
import { ActionButton, DISABLED, FOCUS, round } from "../ui/kit";
import { Explore } from "./Explore";
import { CloudAssets, cloudOpen } from "./ExternalAssets";
import { GenerateComposer } from "./panels/Generate";
import { Viewer } from "./panels/Viewer";

const STUDIO_TABS: readonly { id: StudioSection; label: () => string; icon: IconName }[] = [
  { id: "create", label: () => t("work.create"), icon: "Wand2" },
  { id: "media", label: () => t("ux.v2.studio.tab.media"), icon: "Images" },
  { id: "examples", label: () => t("asset.examples"), icon: "Sparkles" },
];

export function Studio() {
  let lastProjectId: string | null = null;
  effect(() => {
    const pid = currentProject()?.id ?? null;
    if (workflowEngine() === "loading") {
      untracked(() => refreshWorkflows());
    }
    if (pid === null || pid === lastProjectId) return;
    lastProjectId = pid;
    untracked(() => {
      refreshWorkflows();
      refreshProviders();
      refreshLibrary();
    });
  });

  effect(() => {
    const pid = currentProject()?.id ?? null;
    if (pid === null) return;
    const lib = library();
    if (lib.projectId === pid) syncUiKitProjectAssets(pid, lib.assets);
  });

  const active = () => studioSection();

  return (
    <View class="h-full w-full min-h-0 flex-col overflow-hidden bg-background" accessibilityLabel="screen-studio">
      <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-4 border-b border-border/70 px-6 py-3.5">
        <View class="min-w-0 gap-0.5">
          <Text class="text-base font-semibold tracking-tight text-foreground" accessibilityLabel="studio-title">
            {t("ux.v2.studio.title")}
          </Text>
          <Text class="line-clamp-1 text-xs text-muted-foreground" accessibilityLabel="studio-subtitle">
            {t("ux.v2.studio.subtitle")}
          </Text>
        </View>

        <View class="flex-row flex-wrap items-center gap-2">
          <Tabs
            orientation="horizontal"
            accessibilityLabel="studio-mode-tabs"
            class={`inline-flex flex-row flex-nowrap items-center gap-0.5 bg-muted p-0.5 ${round("control")}`}
            indicatorClass={`inset-y-0.5 bg-background ${round("chip")}`}
          >
            {STUDIO_TABS.map((item) => {
              const selected = () => active() === item.id;
              return (
                <Tab
                  accessibilityLabel={`studio-mode-${item.id}`}
                  selected={selected()}
                  onPress={() => openStudio(item.id)}
                  class={`h-8 min-h-0 shrink-0 inline-flex flex-row items-center justify-center gap-1.5 whitespace-nowrap px-3 text-xs font-medium hover:bg-accent selected:bg-background ${
                    animated() ? "transition-colors" : ""
                  } ${FOCUS} ${DISABLED} ${round("chip")}`}
                >
                  <Glyph name={item.icon} size={GLYPH_SIZE.badge} tone={selected() ? "primary" : "neutral"} />
                  <Text class={`whitespace-nowrap text-xs font-medium ${selected() ? "text-foreground" : "text-muted-foreground"}`}>
                    {item.label()}
                  </Text>
                </Tab>
              );
            })}
          </Tabs>
          {active() === "create" ? (
            <ActionButton
              icon="Cloud"
              label={t("ux.v2.studio.cloudLibraries")}
              accessibilityLabel="studio-cloud-libraries"
              onPress={() => cloudOpen.set(true)}
            />
          ) : null}
        </View>
      </View>

      <View class="min-h-0 w-full flex-1 flex-col overflow-hidden">
        {active() === "create" ? (
          <View class="min-h-0 flex-1 flex-col overflow-hidden" accessibilityLabel="studio-section-create">
            <GenerateComposer embedded />
          </View>
        ) : active() === "media" ? (
          <View class="min-h-0 flex-1 flex-col overflow-hidden" accessibilityLabel="studio-section-media">
            <Viewer embedded requireSelection />
          </View>
        ) : (
          <View class="min-h-0 flex-1 flex-col overflow-hidden" accessibilityLabel="studio-section-examples">
            <Explore embedded />
          </View>
        )}
      </View>

      <CloudAssets />
    </View>
  );
}
