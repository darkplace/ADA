import { Scroll, Text, View, signal } from "nsh";
import { Button, Collapsible, Input } from "nsh/base";
import { goalLabel } from "./labels";
import { Chip, SwitchField } from "../ui/inputs";
import { ActionButton, FOCUS, HintBox, IconButton, InfoHint, round, Tip } from "../ui/kit";
import { Badge, ErrorBanner } from "../ui/surfaces";
import { GLYPH_SIZE, Glyph } from "../glyph";
import {
  applyTemplate,
  deleteTemplate,
  exportTemplates,
  favoriteIds,
  goalBudgetOf,
  goalModeOf,
  ideasOf,
  importTemplates,
  isStarter,
  pickerName,
  pickerOpen,
  pickerQuery,
  pickerScope,
  saveTemplate,
  savedTemplates,
  setGoalBudget,
  setGoalMode,
  shownTemplates,
  templateIoBusy,
  templateIoError,
  toggleFavorite,
  varsOf,
  type TaskTemplate,
} from "../projectview";
import { t } from "../store";
import type { Project } from "../types";

// The two things the legacy puts between the request box and Start: the ideas (the prompt library and
// the suggestions of the goal) and the goal mode. Both only fill or flag the draft of the composer.

function TemplateRow(props: { project: Project; template: TaskTemplate; onUse: (text: string) => void; onStart: (text: string) => void }) {
  const tpl = () => props.template;
  const favorite = () => favoriteIds().includes(tpl().id);
  const text = () => applyTemplate(tpl().request, varsOf(props.project, goalLabel(props.project.goal)));
  return (
    <View class={`gap-1.5 border border-border/80 bg-background/60 p-2.5 ${round("control")}`} accessibilityLabel={`template ${tpl().id}`}>
      <View class="flex-row items-center gap-1.5">
        <Tip tip={<HintBox text={favorite() ? t("templates.favoriteRemove") : t("templates.favoriteAdd")} />}>
          <Button
            accessibilityLabel={`template-favorite ${tpl().id}`}
            onPress={() => toggleFavorite(tpl().id)}
            class={`items-center justify-center p-0.5 hover:bg-accent ${round("chip")} ${FOCUS}`}
          >
            <Glyph name="Star" size={GLYPH_SIZE.section} tone={favorite() ? "warning" : "neutral"} />
          </Button>
        </Tip>
        <Text class="line-clamp-1 min-w-0 flex-1 text-xs font-medium text-foreground">{tpl().name}</Text>
        <Badge text={isStarter(tpl().id) ? t("prompt.starter") : t("prompt.saved")} tone={isStarter(tpl().id) ? "neutral" : "primary"} />
        {tpl().goal === "any" ? null : <Badge text={goalLabel(tpl().goal)} />}
        {tpl().targetKind === "any" ? null : <Badge text={tpl().targetKind} />}
      </View>
      <Text class="line-clamp-2 text-xs text-muted-foreground">{text()}</Text>
      <View class="flex-row items-center gap-1.5">
        <ActionButton small label={t("prompt.use")} accessibilityLabel={`template-use ${tpl().id}`} onPress={() => props.onUse(text())} />
        <ActionButton
          small
          icon="Play"
          label={t("common.start", "projects")}
          accessibilityLabel={`template-start ${tpl().id}`}
          hint={t("templates.useAndStart")}
          onPress={() => props.onStart(text())}
        />
        {isStarter(tpl().id) ? null : (
          <View class="ms-auto">
            <ActionButton small icon="Trash2" label={t("templates.delete")} accessibilityLabel={`template-delete ${tpl().id}`} destructive onPress={() => deleteTemplate(tpl().id)} />
          </View>
        )}
      </View>
    </View>
  );
}

/** The prompt library: the starters of the goal, the templates saved in settings and the favorites. */
function TemplatePicker(props: { project: Project; request: string; onUse: (text: string) => void; onStart: (text: string) => void }) {
  const p = () => props.project;
  const use = (text: string): void => {
    props.onUse(text);
    pickerOpen.set(false);
  };
  const start = (text: string): void => {
    props.onStart(text);
    pickerOpen.set(false);
  };
  return (
    <View class={`gap-2.5 border border-border/80 bg-card p-3 ${round("card")}`} accessibilityLabel="template-picker">
      <View class="flex-row items-center gap-2 border-b border-border/70 pb-2">
        <Glyph name="Search" size={GLYPH_SIZE.action} tone="neutral" />
        <Input
          accessibilityLabel="template-search"
          value={pickerQuery()}
          onChange={(e) => pickerQuery.set(e.value)}
          placeholder={t("prompt.search")}
          class={`h-8 min-w-0 flex-1 border border-border/80 bg-input px-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
        />
        <IconButton
          icon="Download"
          label="template-export"
          hint={t("prompt.export")}
          disabled={savedTemplates().length === 0 || templateIoBusy() !== null}
          onPress={() => exportTemplates()}
        />
        <IconButton
          icon="Upload"
          label="template-import"
          hint={t("prompt.import")}
          disabled={templateIoBusy() !== null}
          onPress={() => importTemplates()}
        />
      </View>
      {templateIoError() === null ? null : <ErrorBanner text={templateIoError()!} compact />}
      <View class="flex-row flex-wrap items-center gap-1.5">
        <Chip small label={t("templates.thisGoal")} accessibilityLabel="template-scope goal" active={pickerScope() === "goal"} onPress={() => pickerScope.set("goal")} />
        <Chip small label={t("templates.all")} accessibilityLabel="template-scope all" active={pickerScope() === "all"} onPress={() => pickerScope.set("all")} />
        <Text class="ms-auto text-xs text-muted-foreground" accessibilityLabel="template-count">
          {t("templates.count").replace("{n}", String(shownTemplates(p()).length))}
        </Text>
      </View>
      <View class="flex-row items-center gap-2">
        <Input
          accessibilityLabel="template-name"
          value={pickerName()}
          onChange={(e) => pickerName.set(e.value)}
          placeholder={t("prompt.name")}
          class={`h-8 min-w-0 flex-1 border border-border/80 bg-input px-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
        />
        <ActionButton
          small
          icon="Save"
          label={t("prompt.saveCurrent")}
          accessibilityLabel="template-save"
          disabled={props.request.trim() === ""}
          onPress={() => saveTemplate(p(), pickerName(), props.request)}
        />
      </View>
      <Scroll class="max-h-72" contentClass="gap-1.5 pe-1">
        {shownTemplates(p()).length === 0 ? <Text class="px-2 py-3 text-xs text-muted-foreground">{t("templates.noMatch")}</Text> : null}
        {shownTemplates(p()).map((tpl) => (
          <TemplateRow project={p()} template={tpl} onUse={use} onStart={start} />
        ))}
      </Scroll>
    </View>
  );
}

const ideasOpen = signal(false);

/** The ideas bar, the library and the suggestions of the goal; picking one fills the request. */
export function ProjectIdeas(props: { project: Project; request: string; onUse: (text: string) => void; onStart: (text: string) => void }) {
  const p = () => props.project;
  return (
    <View class="gap-2" accessibilityLabel="project-ideas">
      <View class="flex-row flex-wrap items-center gap-2">
        <ActionButton
          small
          icon="Lightbulb"
          label={t("ux.ideas")}
          accessibilityLabel="ideas-toggle"
          hint={t("project.ideas")}
          onPress={() => ideasOpen.set(!ideasOpen())}
        />
        <ActionButton
          small
          icon="LayoutTemplate"
          label={t("project.templates")}
          accessibilityLabel="templates-toggle"
          onPress={() => pickerOpen.set(!pickerOpen())}
        />
      </View>
      {pickerOpen() ? <TemplatePicker project={p()} request={props.request} onUse={props.onUse} onStart={props.onStart} /> : null}
      <Collapsible
        open={ideasOpen()}
        content={
          <Scroll class="max-h-44 pt-1" contentClass="flex-row flex-wrap gap-1.5 pe-1" accessibilityLabel="project-ideas-list">
            {ideasOf(p().goal).map((idea, index) => (
              <Button
                accessibilityLabel={`idea ${index}`}
                onPress={() => {
                  props.onUse(idea);
                  ideasOpen.set(false);
                }}
                class={`min-w-56 flex-1 border border-border/70 bg-background/60 px-2.5 py-2 text-start hover:bg-accent ${round("control")} ${FOCUS}`}
              >
                <Text class="line-clamp-2 text-xs text-muted-foreground">{idea}</Text>
              </Button>
            ))}
          </Scroll>
        }
      />
    </View>
  );
}

/** Run as goal: the switch and, once on, the token budget the goal may spend (0 is no budget). */
export function GoalMode(props: { project: Project }) {
  const id = () => props.project.id;
  return (
    <View class="gap-2" accessibilityLabel="project-goal-mode">
      <View class="flex-row flex-wrap items-center gap-3">
        <View class="shrink-0">
          <SwitchField field="goalMode" label={t("project.runAsGoal")} checked={goalModeOf(id())} onChange={(on) => setGoalMode(id(), on)} />
        </View>
        {goalModeOf(id()) ? (
          <View class="flex-row items-center gap-2">
            <Text class="text-xs text-muted-foreground">{t("project.goalBudget", "goal")}</Text>
            <Input
              accessibilityLabel="goal-budget"
              value={goalBudgetOf(id())}
              placeholder="0"
              onChange={(e) => setGoalBudget(id(), e.value)}
              class={`h-8 w-28 border border-border/80 bg-input px-2 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
            />
            <InfoHint label={t("project.goalBudget", "goal")} text={t("project.goalBudgetHint")} />
          </View>
        ) : null}
      </View>
    </View>
  );
}
