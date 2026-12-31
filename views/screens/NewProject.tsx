// New project 3-step guided wizard: Step 1 (unified goal selection + collapsible Jev intent),
// Step 2 (App brief or REA source target + conditional malware/unlock panels), Step 3 (2x2 summary
// with HoverCard runtime details, ActionBrief, and collapsible advanced chain/folder settings).
import { Scroll, Text, computed, token, View } from "nsh";
import { Button, Checkbox, HoverCard, Input, Radio, RadioGroup, Tab, Tabs } from "nsh/base";
import { ActionBrief } from "./ActionBrief";
import { TargetEditor, boostersForGoal, openBoosterPanel } from "./TargetEditor";
import { goalIcon, goalLabel } from "./labels";
import { TextField } from "../ui/inputs";
import { ActionButton, DISABLED, FOCUS, HintBox, InfoHint, Tip, fullTip, round } from "../ui/kit";
import { Badge, CollapsibleSection, ErrorBanner, FormError, SectionCard } from "../ui/surfaces";
import { GLYPH_SIZE, Glyph, GlyphTile, type GlyphTone } from "../glyph";
import type { IconName } from "../icons";
import {
  GOAL_FAMILIES,
  PRIVATE_GOAL,
  type Source,
  type WizardStep,
  analysis,
  analysisBusy,
  blockers,
  canCreate,
  canVisitStep,
  chooseGoal,
  classifyIntent,
  createProject,
  derivedName,
  effectiveName,
  goToStep,
  intentBusy,
  intentError,
  intentOpen,
  intentText,
  nameFrom,
  nextStep,
  npError,
  npPicked,
  parentFolder,
  pickParentFolder,
  pickSource,
  pickTargetFile,
  pickTargetFolder,
  prevStep,
  refineStarter,
  refining,
  resetTarget,
  runAnalysis,
  starterPrompt,
  step1Ready,
  step2Ready,
  stepError,
  submitUrl,
  suggestion,
  typeTarget,
  urlDraft,
  urlError,
  urlSettled,
  useAppDataFolder,
  wizardStep,
} from "../newproject";
import { builderBackendState } from "../builder-backend";
import { closeForm, createMode, pairForDisplay, projectDraft, saving, setProjectField, snapshot, t } from "../store";
import { APP_KINDS, kindLabel } from "../pipeline";
import type { AppProjectKind, ChainTarget } from "../types";

const INTENT_MAX = 280;
const d = projectDraft;
const choices = () => snapshot().choices;

const providerLabel = (id: string): string => snapshot().providers.find((p) => p.id === id)?.label ?? id;
const orNoModel = (model: string): string => (model.trim() === "" ? t("common.none") : model);
const isDefaultSpecialist = (runtime: string): boolean => runtime === "" || runtime === "default";
const pairedDraftModel = (): string => pairForDisplay(d().provider, d().model).model;
const specialistSummary = (): string =>
  isDefaultSpecialist(d().specialistRuntime)
    ? `${t("common.default")} · ${providerLabel(d().provider)} · ${orNoModel(pairedDraftModel())}`
    : `${d().specialistRuntime} · ${orNoModel(d().specialistModel)}`;

const SOURCE_META: Record<Source, { icon: IconName; title: string; hint: string }> = {
  folder: { icon: "FolderTree", title: "np.target.folder", hint: "np.target.folderHint" },
  url: { icon: "Link", title: "np.target.url", hint: "np.target.urlHint" },
  file: { icon: "FileSearch", title: "np.target.file", hint: "np.target.fileHint" },
};

const APP_KIND_ICONS: Record<AppProjectKind, IconName> = {
  web: "Globe",
  desktop: "AppWindow",
  game2d: "Shapes",
  api: "Server",
  video: "Film",
};

const isAbliterated = (model: string): boolean => /abliterated|uncensored|dolphin|hermes/i.test(model);

const GOAL_TONES: Record<string, GlyphTone> = {
  create: "success",
  understand: "primary",
  compare: "violet",
  reimplement: "violet",
  recomp: "violet",
  port: "primary",
  integrate: "success",
  debug: "warning",
  unlock: "warning",
  malware: "destructive",
  security: "success",
  extract: "warning",
};

const goalTone = (goal: string): GlyphTone => GOAL_TONES[goal] ?? "primary";

function describeGoal(goal: string): string {
  const dk = `gd.${goal}`;
  const dv = t(dk);
  return dv !== dk ? dv : "";
}

function facetLabel(group: "artifact" | "source" | "outcome", value: string): string {
  const key = `intent.facet.${group}.${value}`;
  const text = t(key);
  return text === key ? value : text;
}

const STEPS: { id: WizardStep; labelKey: string; icon: IconName }[] = [
  { id: 1, labelKey: "settings.goal", icon: "Sparkles" },
  { id: 2, labelKey: "examples.source", icon: "Target" },
  { id: 3, labelKey: "setup.review", icon: "CheckCircle2" },
];

// ---- Shared Pieces ----------------------------------------------------------------------------

function GoalCard(props: { goal: string; fullSpan?: boolean }) {
  const selected = () => d().goal === props.goal;
  const desc = () => describeGoal(props.goal);
  const title = () => goalLabel(props.goal);
  return (
    <Tip tip={desc() !== "" ? fullTip(`${title()} — ${desc()}`) : undefined} class={props.fullSpan ? "col-span-2 min-w-0" : "min-w-0"}>
      <Radio
        accessibilityLabel={`goal ${props.goal}`}
        checked={selected()}
        onChange={() => chooseGoal(props.goal)}
        class={`group w-full min-w-0 flex-row items-start gap-3.5 border p-4 text-start hover:border-primary/40 hover:bg-accent/60 ${
          selected() ? "border-primary bg-primary/10" : "border-border/80 bg-card"
        } ${round("card")} ${FOCUS} ${DISABLED}`}
        checkedStyle={{ borderColor: token("primary") }}
      >
        <View class="pt-0.5"><GlyphTile name={goalIcon(props.goal)} tone={selected() ? "primary" : goalTone(props.goal)} small /></View>
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-sm font-semibold leading-snug text-foreground">{title()}</Text>
          {desc() === "" ? null : (
            <Text class="text-xs leading-relaxed text-muted-foreground">{desc()}</Text>
          )}
        </View>
        <View class="mt-0.5 size-4 shrink-0 items-center justify-center rounded-full border border-border group-checked:border-primary">
          <View class="size-2 rounded-full bg-primary opacity-0 group-checked:opacity-100" />
        </View>
      </Radio>
    </Tip>
  );
}

function SourceChoice(props: { icon: IconName; title: string; hint: string; selected: boolean; onPress: () => void }) {
  return (
    <Tip tip={fullTip(`${props.title} — ${props.hint}`)} class="min-w-44 flex-1">
      <Button
        accessibilityLabel={props.title}
        selected={props.selected}
        onPress={props.onPress}
        class={`w-full min-w-0 flex-row items-start gap-3.5 border p-4 text-start hover:border-primary/40 hover:bg-accent/60 ${
          props.selected ? "border-primary bg-primary/10" : "border-border/80 bg-card"
        } ${round("card")} ${FOCUS} ${DISABLED}`}
        selectedStyle={{ borderColor: token("primary") }}
      >
        <GlyphTile name={props.icon} tone={props.selected ? "primary" : "neutral"} />
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-sm font-medium text-foreground">{props.title}</Text>
          <Text class="text-xs leading-relaxed text-muted-foreground">{props.hint}</Text>
        </View>
      </Button>
    </Tip>
  );
}

function ParentFolderPicker() {
  return (
    <View class="flex-row flex-wrap items-center gap-2">
      <Glyph name="FolderOpen" size={GLYPH_SIZE.badge} tone="neutral" />
      <Text class="text-xs text-muted-foreground">{t("np.savedIn")}</Text>
      <Text class="font-mono text-xs text-foreground" accessibilityLabel="np-saved-folder">
        {parentFolder() !== null ? `${parentFolder()}/…` : t("np.appData")}
      </Text>
      <ActionButton
        small
        icon="FolderOpen"
        label={t("np.chooseFolder")}
        accessibilityLabel={t("np.chooseFolder")}
        onPress={pickParentFolder}
      />
      {parentFolder() !== null ? (
        <ActionButton
          small
          label={t("np.useAppData")}
          accessibilityLabel={t("np.useAppData")}
          onPress={useAppDataFolder}
        />
      ) : null}
    </View>
  );
}

// ---- Step 1: Choose Goal (Unified) ------------------------------------------------------------

function StepGoal() {
  const allFamilyGoals = new Set<string>(GOAL_FAMILIES.flatMap((f) => [...f.goals]));
  const extraGoals = () => choices().goals.filter((g) => !allFamilyGoals.has(g));

  return (
    <Scroll class="min-h-0 min-w-0 flex-1" contentClass="gap-5 pe-1 pb-6" accessibilityLabel="np-step-1-pane">
      <CollapsibleSection
        title={t("intent.heading")}
        icon="Sparkles"
        info={t("intent.privacy")}
        label="np-intent-accordion"
        triggerLabel="np-intent-toggle"
        open={intentOpen()}
        onOpenChange={(open) => intentOpen.set(open)}
        badge={starterPrompt() ? <Badge text={t("intent.selected")} tone="ok" /> : undefined}
        contentClass="gap-3 border-t border-border/60 p-4"
      >
        <Input
          accessibilityLabel={t("intent.placeholder")}
          value={intentText()}
          maxLength={INTENT_MAX}
          onChange={(e) => intentText.set(e.value)}
          placeholder={t("intent.placeholder")}
          class={`h-9 w-full min-w-0 border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`}
        />
        <View class="flex-row items-center justify-between gap-2">
          <View class="flex-row items-center gap-1.5">
            <Text class="text-xs tabular-nums text-muted-foreground">{`${intentText().trim().length}/${INTENT_MAX}`}</Text>
            <InfoHint label={t("intent.heading")} text={t("intent.privacy")} />
          </View>
          <ActionButton
            icon="Sparkles"
            label={intentBusy() ? t("intent.asking") : t("intent.suggest")}
            accessibilityLabel={t("intent.suggest")}
            disabled={intentBusy() || intentText().trim().length < 3}
            onPress={classifyIntent}
          />
        </View>
        {intentError() !== null ? (
          <Text class="text-xs text-destructive">{t(intentError() ?? "")}</Text>
        ) : null}

        {suggestion() !== null ? (
          <View class="mt-1 gap-2.5 border-t border-border/60 pt-3" accessibilityLabel="intent-suggestions">
            <Text class="text-xs text-muted-foreground">
              {t("intent.read")
                .replace("{artifact}", facetLabel("artifact", suggestion()!.facets.artifact))
                .replace("{source}", facetLabel("source", suggestion()!.facets.source))
                .replace("{outcome}", facetLabel("outcome", suggestion()!.facets.outcome))}
            </Text>
            {!suggestion()?.confident ? <Text class="text-xs text-warning">{t("intent.unsure")}</Text> : null}
            <View class="gap-1.5">
              {suggestion()?.candidates.map((c, index) => {
                const chosen = d().goal === c.goal && starterPrompt()?.goal === c.goal;
                return (
                  <View class={`flex-row items-center justify-between border px-3 py-2 ${chosen ? "border-primary bg-primary/10" : "border-border/70 bg-background/40"} ${round("control")}`}>
                    <View class="flex-row items-center gap-2">
                      <Text class="text-xs font-medium text-foreground">{t(`goal.${c.goal}`)}</Text>
                      {suggestion()?.confident && index === 0 ? (
                        <Badge text={t("intent.suggested")} tone="ok" />
                      ) : null}
                      <Text class="text-xs tabular-nums text-muted-foreground">{`${Math.round(c.confidence * 100)}%`}</Text>
                    </View>
                    <ActionButton
                      small
                      label={chosen ? t("intent.selected") : t("intent.use")}
                      accessibilityLabel={chosen ? t("intent.selected") : t("intent.use")}
                      onPress={() => {
                        chooseGoal(c.goal);
                        starterPrompt.set({ goal: c.goal, text: c.prompt });
                        setProjectField("starterRequest", c.prompt);
                      }}
                    />
                  </View>
                );
              })}
            </View>

            {starterPrompt() !== null ? (
              <View class="mt-1 gap-2 border-t border-border/60 pt-3">
                <Text class="text-xs font-medium text-foreground">{t("intent.starter")}</Text>
                <Text class="text-xs text-muted-foreground">{t("intent.starterHint")}</Text>
                <Input
                  accessibilityLabel={t("intent.starter")}
                  multiline
                  value={starterPrompt()?.text ?? ""}
                  onChange={(e) => {
                    const cur = starterPrompt();
                    if (cur) starterPrompt.set({ goal: cur.goal, text: e.value });
                    setProjectField("starterRequest", e.value);
                  }}
                  class={`min-h-20 w-full min-w-0 border border-border/80 bg-input px-3 py-2 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`}
                />
                <View class="flex-row items-center gap-2">
                  <ActionButton
                    small
                    icon="Sparkles"
                    label={refining() ? t("intent.refining") : t("intent.refine")}
                    accessibilityLabel={t("intent.refine")}
                    disabled={refining()}
                    onPress={refineStarter}
                  />
                  <Text class="text-xs text-muted-foreground">{t("intent.refineHint")}</Text>
                </View>
              </View>
            ) : null}
          </View>
        ) : null}
      </CollapsibleSection>

      <SectionCard header="tinted" label="np-goal" title={t("np.want.title")} icon="Sparkles" tone="violet" info={t("np.want.desc")}>
        <RadioGroup accessibilityLabel={t("settings.goal")} class="gap-5 p-4">
          {GOAL_FAMILIES.map((family) => (
            <View class="gap-2.5" accessibilityLabel={`goal-family ${family.id}`}>
              <Text class="text-xs font-medium tracking-wide text-muted-foreground uppercase">{t(family.labelKey)}</Text>
              <View class={family.goals.length === 1 ? "grid grid-cols-1 gap-3" : "grid grid-cols-2 gap-3"}>
                {family.goals.map((goal) => (
                  <GoalCard goal={goal} />
                ))}
              </View>
            </View>
          ))}
          {extraGoals().length > 0 ? (
            <View class={extraGoals().length === 1 ? "grid grid-cols-1 gap-3" : "grid grid-cols-2 gap-3"}>
              {extraGoals().map((goal) => (
                <GoalCard goal={goal} />
              ))}
            </View>
          ) : null}
        </RadioGroup>
      </SectionCard>
    </Scroll>
  );
}

// ---- Step 2: Source or App Brief --------------------------------------------------------------

function AppBriefStep() {
  return (
    <Scroll class="min-h-0 min-w-0 flex-1" contentClass="gap-5 pe-1 pb-6" accessibilityLabel="np-app-pane">
      <SectionCard
        header="tinted"
        label="np-app-card"
        title={t("np.source.createTitle")}
        icon="FilePlus2"
        tone="primary"
        info={t("np.source.createHint")}
        action={<Badge text={t("pipeline.createApp")} tone="ok" />}
      >
        <View class="gap-4 p-5">
          <TextField
            field="name"
            label={t("np.name")}
            value={d().name}
            onChange={(value) => {
              setProjectField("name", value);
              stepError.set(null);
            }}
            maxLength={choices().limits.name}
            placeholder={t("np.namePlaceholder")}
            disabled={saving()}
          />

          <View class="gap-1.5">
            <Text class="text-xs text-muted-foreground">{t("pipeline.projectType")}</Text>
            <RadioGroup axis="horizontal" class="flex-row flex-wrap gap-2" accessibilityLabel="appKind-group">
              {APP_KINDS.map((kind) => {
                const active = () => d().appKind === kind;
                return (
                  <Radio
                    accessibilityLabel={`appKind ${kind}`}
                    checked={active()}
                    disabled={saving()}
                    onChange={() => setProjectField("appKind", kind as AppProjectKind)}
                    class={`group h-9 min-h-0 flex-row items-center gap-2 border px-3 text-xs font-medium ${round("control")} ${FOCUS} ${DISABLED} ${
                      active()
                        ? "border-primary bg-primary/15 text-primary"
                        : "border-border/80 bg-background/50 text-muted-foreground hover:border-primary/40 hover:bg-accent/60 hover:text-foreground"
                    }`}
                  >
                    <Glyph name={APP_KIND_ICONS[kind]} size={GLYPH_SIZE.badge} tone={active() ? "primary" : "neutral"} />
                    <Text class={`text-xs font-medium ${active() ? "text-primary" : "text-foreground"}`}>{kindLabel(kind)}</Text>
                  </Radio>
                );
              })}
            </RadioGroup>
          </View>

          <TextField
            field="brief"
            label={t("builder.brief")}
            value={d().brief}
            onChange={(value) => {
              setProjectField("brief", value);
              stepError.set(null);
            }}
            multiline
            class="min-h-32 py-2"
            placeholder={t("project.requestPlaceholder")}
            maxLength={choices().limits.text}
            disabled={saving()}
          />
        </View>
      </SectionCard>

      <CollapsibleSection
        title={t("np.savedIn")}
        icon="FolderOpen"
        label="np-app-folder"
        triggerLabel="np-app-folder-toggle"
        defaultOpen={false}
        contentClass="border-t border-border/60 p-4"
      >
        <ParentFolderPicker />
      </CollapsibleSection>
    </Scroll>
  );
}

function ReverseSourceStep() {
  const target = () => d().targetPath.trim();
  const kind = computed((): Source => d().targetKind as Source);
  const hasInput = computed((): boolean => kind() === "folder" || kind() === "file");
  const isChosen = computed((): boolean => {
    if (!npPicked()) return false;
    const k = kind();
    if (k === "folder" || k === "file") return true;
    if (k === "url") return urlSettled();
    return false;
  });
  const isMalware = () => d().goal === "malware";
  const isUnlock = () => d().goal === PRIVATE_GOAL;
  const primaryModel = () => (isDefaultSpecialist(d().specialistRuntime) ? d().model.trim() : d().specialistModel.trim());

  return (
    <Scroll class="min-h-0 min-w-0 flex-1" contentClass="gap-5 pe-1 pb-6" accessibilityLabel="np-pane">
      <SectionCard
        header="tinted"
        label="np-source"
        title={t("np.source.title")}
        icon="Target"
        tone="primary"
        info={t("np.source.desc")}
        action={<Badge text={t("pipeline.reverseMode")} tone="info" />}
      >
        <View class="gap-4 p-5">
          {isChosen() ? (
            <View
              class={`flex-col gap-3 border border-primary/40 bg-primary/5 p-4 ${round("card")}`}
              accessibilityLabel="np-target-chosen"
            >
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <GlyphTile name={SOURCE_META[kind()].icon} tone="primary" small />
                  <Badge text={kind().toUpperCase()} tone="info" />
                  <Tip tip={fullTip(target())} class="min-w-0 flex-1">
                    <Text class="truncate font-mono text-xs text-foreground" accessibilityLabel="target-path">
                      {target()}
                    </Text>
                  </Tip>
                </View>
                <ActionButton small label={t("np.source.change")} accessibilityLabel={t("np.source.change")} onPress={resetTarget} />
              </View>
              {hasInput() ? (
                <View class="flex-row items-center gap-2">
                  <Input
                    accessibilityLabel={t(SOURCE_META[kind()].title)}
                    value={d().targetPath}
                    onChange={(e) => typeTarget(e.value)}
                    placeholder={kind() === "folder" ? "/path/to/folder" : "/path/to/file.bin"}
                    class={`h-9 min-w-0 flex-1 border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`}
                  />
                  <ActionButton
                    icon={kind() === "folder" ? "FolderOpen" : "FileSearch"}
                    label={t("np.chooseFolder")}
                    accessibilityLabel="np-target-browse"
                    onPress={() => {
                      if (kind() === "folder") pickTargetFolder();
                      else pickTargetFile();
                    }}
                  />
                </View>
              ) : null}
            </View>
          ) : (
            <View class="gap-3.5">
              <View class="flex-row flex-wrap gap-3">
                <SourceChoice
                  icon="FolderTree"
                  title={t("np.target.folder")}
                  hint={t("np.target.folderHint")}
                  selected={false}
                  onPress={() => {
                    pickSource("folder");
                    pickTargetFolder();
                  }}
                />
                <SourceChoice
                  icon="Link"
                  title={t("np.target.url")}
                  hint={t("np.target.urlHint")}
                  selected={npPicked() && kind() === "url"}
                  onPress={() => pickSource("url")}
                />
                <SourceChoice
                  icon="FileSearch"
                  title={t("np.target.file")}
                  hint={t("np.target.fileHint")}
                  selected={false}
                  onPress={() => {
                    pickSource("file");
                    pickTargetFile();
                  }}
                />
              </View>

              {npPicked() && kind() === "url" ? (
                <View class="gap-2 pt-1">
                  <View class="flex-row items-center gap-2">
                    <Input
                      accessibilityLabel={t("np.target.url")}
                      value={urlDraft()}
                      onChange={(e) => {
                        urlDraft.set(e.value);
                        urlError.set("");
                      }}
                      placeholder={t("np.urlPlaceholder")}
                      class={`h-9 min-w-0 flex-1 border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`}
                    />
                    <ActionButton label={t("np.urlUse")} accessibilityLabel={t("np.urlUse")} onPress={submitUrl} />
                  </View>
                  {urlError() !== "" ? <Text class="text-xs text-destructive">{t(urlError())}</Text> : null}
                </View>
              ) : null}
            </View>
          )}

          <TextField
            field="name"
            label={t("np.name")}
            value={d().name}
            placeholder={derivedName() === "" ? t("np.namePlaceholder") : derivedName()}
            maxLength={choices().limits.name}
            onChange={(v) => {
              setProjectField("name", v);
              stepError.set(null);
            }}
          />
          {npError() !== null ? <ErrorBanner text={npError() ?? ""} compact /> : null}
        </View>
      </SectionCard>

      {isMalware() ? (
        <View class={`gap-2.5 border border-primary/40 bg-card p-4 ${round("card")}`} accessibilityLabel="malware-analysis-panel">
          <View class="flex-row items-center gap-2">
            <Glyph name="ShieldAlert" size={GLYPH_SIZE.action} tone="primary" />
            <Text class="text-sm font-medium text-foreground">{t("np.analysis.title")}</Text>
          </View>
          <Text class="text-xs leading-relaxed text-muted-foreground">{t("np.goal.malware")}</Text>
          {d().targetPath.trim() !== "" ? (
            <View class="gap-2 border-t border-border/60 pt-2.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs text-muted-foreground">{t("np.analysis.hint")}</Text>
                <ActionButton
                  small
                  label={analysisBusy() ? t("np.analysis.running") : analysis() ? t("np.analysis.rerun") : t("np.analysis.run")}
                  accessibilityLabel={t("np.analysis.run")}
                  disabled={analysisBusy()}
                  onPress={runAnalysis}
                />
              </View>
              {d().targetKind === "folder" ? <Text class="text-xs text-muted-foreground">{t("np.analysis.folder")}</Text> : null}
              {analysis() ? (
                <View class="flex-row items-center gap-2 pt-1">
                  <Badge text={analysis()!.verdict} tone="warn" />
                  <Text class="text-xs text-foreground">{`${analysis()?.score}/100`}</Text>
                  <Text class="text-xs text-muted-foreground">{`· ${t("np.analysis.startHint")}`}</Text>
                </View>
              ) : null}
            </View>
          ) : null}
        </View>
      ) : null}

      {isUnlock() ? (
        <View class={`gap-2.5 border border-warning/40 bg-card p-4 ${round("card")}`} accessibilityLabel="np-private">
          <View class="flex-row items-center gap-2">
            <Glyph name="Unlock" size={GLYPH_SIZE.action} tone="warning" />
            <Text class="text-sm font-medium text-foreground">{t("goal.unlock")}</Text>
          </View>
          <Text class="text-xs leading-relaxed text-muted-foreground">{t("np.goal.unlockWarning")}</Text>
          <Checkbox
            accessibilityLabel={t("np.goal.consent")}
            checked={d().privateUseAcknowledged}
            onChange={(event) => {
              setProjectField("privateUseAcknowledged", event.checked);
              stepError.set(null);
            }}
            class={`group min-w-0 flex-row items-start gap-2.5 py-0.5 ${FOCUS} ${DISABLED}`}
            indicatorClass={`mt-0.5 size-4 shrink-0 items-center justify-center border border-border bg-input checked:border-primary checked:bg-primary ${round("chip")}`}
            indicator={
              d().privateUseAcknowledged ? (
                <Glyph name="Check" size={GLYPH_SIZE.badge} color="primary-foreground" />
              ) : undefined
            }
          >
            <Text class="min-w-0 flex-1 text-sm text-foreground">{t("np.goal.consent")}</Text>
          </Checkbox>
          <View class="flex-row items-center gap-2">
            <Text class={`text-xs ${isAbliterated(primaryModel()) ? "text-muted-foreground" : "text-warning"}`}>
              {isAbliterated(primaryModel())
                ? t("np.goal.abliterated").replace("{model}", primaryModel())
                : primaryModel() !== ""
                  ? t("np.goal.mayRefuse").replace("{model}", primaryModel())
                  : t("np.goal.noModel")}
            </Text>
            {isAbliterated(primaryModel()) ? null : <InfoHint label={t("goal.unlock")} text={t("abliterated.hint")} />}
          </View>
        </View>
      ) : null}
    </Scroll>
  );
}

// ---- Step 3: Review & Create ------------------------------------------------------------------

function SummaryCell(props: { label: string; value: string; sub?: string; icon?: IconName; tone?: GlyphTone; monoSub?: boolean }) {
  return (
    <View class={`min-w-52 flex-1 gap-1 border border-border/60 bg-background/40 p-3.5 ${round("card")}`}>
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <View class="flex-row items-center gap-1.5">
        {props.icon ? <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone={props.tone ?? "neutral"} /> : null}
        <Text class="line-clamp-1 min-w-0 flex-1 text-sm font-semibold text-foreground">{props.value}</Text>
      </View>
      {props.sub ? (
        <Tip tip={fullTip(props.sub)} class="min-w-0">
          <Text class={`line-clamp-1 text-xs text-muted-foreground ${props.monoSub ? "font-mono" : ""}`}>{props.sub}</Text>
        </Tip>
      ) : null}
    </View>
  );
}

function AdvancedSection() {
  const orchChoices = (): ChainTarget[] => {
    const chain = d().orchestratorChain ?? [];
    if (chain.length > 0) return chain;
    return [{ provider: d().provider, model: d().model, effort: d().orchestratorEffort ?? "default" }];
  };
  const specChoices = (): ChainTarget[] => [
    isDefaultSpecialist(d().specialistRuntime)
      ? { runtime: "default", model: "", effort: d().specialistEffort, engine: "cli" }
      : { runtime: d().specialistRuntime, model: d().specialistModel, effort: d().specialistEffort, engine: "cli" },
  ];

  const onOrchChange = (next: ChainTarget[]) => {
    const first = next[0];
    projectDraft.set({
      ...d(),
      orchestratorChain: next,
      ...(first?.provider ? { provider: first.provider } : {}),
      ...(first?.model !== undefined
        ? { model: pairForDisplay(first?.provider ? first.provider : d().provider, first.model).model }
        : {}),
      ...(first?.effort ? { orchestratorEffort: first.effort } : {}),
    });
  };

  const onSpecChange = (next: ChainTarget[]) => {
    const first = next[0];
    if (!first) return;
    const nextRuntime = isDefaultSpecialist(first.runtime ?? "") ? "default" : (first.runtime ?? d().specialistRuntime);
    projectDraft.set({
      ...d(),
      specialistRuntime: nextRuntime,
      specialistModel: nextRuntime === "default" ? "" : first.model,
      specialistEffort: nextRuntime === "default" ? "default" : (first.effort ?? d().specialistEffort),
    });
  };

  return (
    <CollapsibleSection
      title={t("np.advanced.title")}
      icon="Cpu"
      info={t("np.advanced.desc")}
      label="np-advanced"
      triggerLabel="np-advanced-toggle"
      defaultOpen={false}
      contentClass="gap-3.5 border-t border-border/60 p-4"
    >
      <TargetEditor
        role="orchestrator"
        choices={orchChoices()}
        mode={d().orchestratorRotate === true ? "rotate" : "fixed"}
        defaultCli={d().specialistRuntime}
        defaultEffort={d().orchestratorEffort ?? "default"}
        onChange={onOrchChange}
        onModeChange={(mode) => setProjectField("orchestratorRotate", mode === "rotate")}
      />
      <View class="border-t border-border/60 pt-3.5">
        <TargetEditor
          role="specialist"
          choices={specChoices()}
          mode={d().specialistRotate ? "rotate" : "fixed"}
          defaultCli={d().specialistRuntime}
          defaultEffort={d().specialistEffort}
          onChange={onSpecChange}
          onModeChange={(mode) => setProjectField("specialistRotate", mode === "rotate")}
        />
      </View>
      <View class="border-t border-border/60 pt-3.5">
        <ParentFolderPicker />
      </View>
    </CollapsibleSection>
  );
}

function StepReview() {
  const isCreate = () => d().goal === "create";
  const goalText = () => (d().goal ? goalLabel(d().goal) : t("np.summary.missing"));
  const targetTitle = () =>
    isCreate()
      ? kindLabel(d().appKind)
      : d().targetPath.trim() !== ""
        ? nameFrom(d().targetPath)
        : t("np.summary.missing");
  const targetSub = () =>
    isCreate()
      ? d().brief.trim()
      : d().targetPath.trim() !== ""
        ? d().targetPath.trim()
        : t("np.summary.noTarget");
  const folderSub = () => (parentFolder() !== null ? `${parentFolder()}/…` : t("np.appData"));

  return (
    <Scroll class="min-h-0 min-w-0 flex-1" contentClass="gap-5 pe-1 pb-6" accessibilityLabel="np-step-3-pane">
      <SectionCard
        header="tinted"
        label="np-summary"
        title={t("np.summary.title")}
        icon="CheckCircle2"
        tone={canCreate() ? "success" : "warning"}
        action={<Badge text={canCreate() ? t("common.ready") : t("setup.needsYou")} tone={canCreate() ? "ok" : "warn"} label="summary-badge" />}
      >
        <View class="gap-4 p-5">
          {/* 2x2 Summary Grid */}
          <View class="gap-3">
            <View class="flex-row flex-wrap gap-3">
              <SummaryCell
                label={t("np.name")}
                value={effectiveName()}
                sub={folderSub()}
                icon="Folder"
                tone="primary"
                monoSub={parentFolder() !== null}
              />
              <SummaryCell
                label={t("np.summary.goal")}
                value={goalText()}
                sub={t(isCreate() ? "pipeline.createApp" : "pipeline.reverseMode")}
                icon={goalIcon(d().goal)}
                tone={goalTone(d().goal)}
              />
            </View>
            <View class="flex-row flex-wrap gap-3">
              <SummaryCell
                label={t(isCreate() ? "pipeline.projectType" : "np.summary.target")}
                value={targetTitle()}
                sub={targetSub()}
                icon={isCreate() ? APP_KIND_ICONS[d().appKind] : "Target"}
                tone="neutral"
                monoSub={!isCreate()}
              />
              <HoverCard
                openDelay={300}
                closeDelay={200}
                placement="bottom"
                align="start"
                popupClass={`w-80 border border-border bg-popover p-3.5 shadow-md ${round("card")}`}
                trigger={
                  <View
                    focusable
                    accessibilityLabel="np-runtime-hover-trigger"
                    tooltip={<HintBox text={`${providerLabel(d().provider)} · ${orNoModel(pairedDraftModel())}`} wide />}
                    class={`min-w-52 flex-1 gap-1 border border-border/60 bg-background/40 p-3.5 hover:border-primary/40 hover:bg-accent/40 ${round("card")} ${FOCUS}`}
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <Text class="text-xs text-muted-foreground">{t("np.summary.orchestrator")}</Text>
                      <Glyph name="Cpu" size={GLYPH_SIZE.badge} tone="neutral" />
                    </View>
                    <Text class="line-clamp-1 text-sm font-semibold text-foreground">
                      {`${providerLabel(d().provider)} · ${orNoModel(pairedDraftModel())}`}
                    </Text>
                    <Text class="line-clamp-1 text-xs text-muted-foreground">
                      {`${t("np.summary.specialist")}: ${specialistSummary()}`}
                    </Text>
                  </View>
                }
              >
                <View class="gap-2.5" accessibilityLabel="np-runtime-hover-card">
                  <View class="gap-0.5">
                    <View class="flex-row items-center justify-between gap-2">
                      <Text class="text-xs font-semibold text-popover-foreground">{t("np.summary.orchestrator")}</Text>
                      <Badge
                        text={d().orchestratorRotate ? t("motores.rotate") : t("motores.fixed")}
                        tone={d().orchestratorRotate ? "info" : "neutral"}
                      />
                    </View>
                    <Text class="font-mono text-xs text-foreground">{`${providerLabel(d().provider)} · ${orNoModel(pairedDraftModel())}`}</Text>
                    <Text class="text-xs text-muted-foreground">{`${t("settings.effort")}: ${d().orchestratorEffort ?? "default"}`}</Text>
                  </View>
                  <View class="gap-0.5 border-t border-border/60 pt-2">
                    <View class="flex-row items-center justify-between gap-2">
                      <Text class="text-xs font-semibold text-popover-foreground">{t("np.summary.specialist")}</Text>
                      <Badge
                        text={d().specialistRotate ? t("motores.rotate") : t("motores.fixed")}
                        tone={d().specialistRotate ? "info" : "neutral"}
                      />
                    </View>
                    <Text class="font-mono text-xs text-foreground">{specialistSummary()}</Text>
                    <Text class="text-xs text-muted-foreground">{`${t("settings.effort")}: ${isDefaultSpecialist(d().specialistRuntime) ? (d().orchestratorEffort ?? "default") : d().specialistEffort}`}</Text>
                  </View>
                  <View class="gap-0.5 border-t border-border/60 pt-2">
                    <Text class="text-xs font-semibold text-popover-foreground">{t("np.summary.builder")}</Text>
                    <Text class="text-xs text-muted-foreground">
                      {snapshot().builder?.backend
                        ? [snapshot().builder!.backend!.name || t("builder.settings.agentAuto"), snapshot().builder!.backend!.model].filter(Boolean).join(" · ")
                        : t("builder.settings.unavailable")}
                    </Text>
                  </View>
                </View>
              </HoverCard>
            </View>
          </View>

          <Text class="text-xs leading-relaxed text-muted-foreground">{t("np.summary.hint")}</Text>

          <View class="flex-row flex-wrap gap-2.5" accessibilityLabel="np-engines-summary">
            <View class={`min-w-44 flex-1 flex-row items-center justify-between gap-2 border border-border/60 bg-background/40 px-3 py-2 ${round("control")}`}>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs text-muted-foreground">{t("settings.tab.builder")}</Text>
                <Text class="line-clamp-1 font-mono text-xs text-foreground">
                  {snapshot().builder?.backend
                    ? [snapshot().builder!.backend!.name || t("builder.settings.agentAuto"), snapshot().builder!.backend!.model].filter(Boolean).join(" · ")
                    : t("builder.settings.unavailable")}
                </Text>
              </View>
              <Badge
                text={
                  builderBackendState(snapshot().builder?.backend) === "ready"
                    ? t("common.ready")
                    : builderBackendState(snapshot().builder?.backend) === "failed"
                      ? t("builder.failed")
                      : builderBackendState(snapshot().builder?.backend) === "missing"
                        ? t("builder.settings.unavailable")
                        : t("settings.checking")
                }
                tone={
                  builderBackendState(snapshot().builder?.backend) === "ready"
                    ? "ok"
                    : builderBackendState(snapshot().builder?.backend) === "failed"
                      ? "bad"
                      : "warn"
                }
              />
            </View>
            <View class={`min-w-44 flex-1 flex-row items-center justify-between gap-2 border border-border/60 bg-background/40 px-3 py-2 ${round("control")}`}>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs text-muted-foreground">{t("settings.integrationsRea")}</Text>
                <Text class="line-clamp-1 font-mono text-xs text-foreground">
                  {snapshot().integrations?.status?.rea?.version || "—"}
                </Text>
              </View>
              <Badge
                text={
                  snapshot().integrations?.status?.rea?.state === "ok"
                    ? t("common.ready")
                    : snapshot().integrations?.status?.rea?.state === "failed"
                      ? t("builder.failed")
                      : t("settings.updateNotChecked")
                }
                tone={
                  snapshot().integrations?.status?.rea?.state === "ok"
                    ? "ok"
                    : snapshot().integrations?.status?.rea?.state === "failed"
                      ? "bad"
                      : "neutral"
                }
              />
            </View>
          </View>

          {blockers().length > 0 ? (
            <View class={`gap-1.5 border border-warning/40 bg-warning/10 p-3 ${round("control")}`} accessibilityLabel="np-blockers">
              {blockers().map((key) => (
                <Text class="text-xs text-warning">{t(key)}</Text>
              ))}
            </View>
          ) : null}

          <FormError />
        </View>
      </SectionCard>

      {d().goal ? (
        <View class={`gap-3 border border-border/70 bg-card p-4 ${round("surface")}`} accessibilityLabel="np-action-brief">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t("np.action.what")}</Text>
            <ActionButton small label={t("np.action.change")} accessibilityLabel={t("np.action.change")} onPress={() => goToStep(1)} />
          </View>
          <ActionBrief goal={d().goal} boosters={boostersForGoal(d().goal)} onOpenPlugin={openBoosterPanel} />
        </View>
      ) : null}

      <AdvancedSection />
    </Scroll>
  );
}

// ---- The Wizard Window ------------------------------------------------------------------------

export function NewProject() {
  const isDone = (stepId: WizardStep): boolean => {
    if (stepId === 1) return step1Ready() && wizardStep() > 1;
    if (stepId === 2) return step2Ready() && wizardStep() > 2;
    return false;
  };

  return (
    <View
      class="mx-auto min-h-0 w-full max-w-4xl flex-1 gap-4 p-5 lg:p-6"
      accessibilityLabel="project-create-form"
    >
      {/* Fixed Header + Interactive Stepper */}
      <View class="shrink-0 gap-3 border-b border-border/60 pb-4">
        <View class="flex-row items-start justify-between gap-4">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-lg font-semibold tracking-tight text-foreground">{t("title.newProject")}</Text>
            <Text class="text-xs leading-relaxed text-muted-foreground">{t("np.lede")}</Text>
          </View>
          <ActionButton
            small
            icon="X"
            label={t("common.cancel")}
            accessibilityLabel={t("common.cancel")}
            onPress={closeForm}
          />
        </View>

        <Tabs
          orientation="horizontal"
          accessibilityLabel="np-stepper"
          indicatorClass={`inset-y-1 border border-border/80 bg-card ${round("chip")}`}
          class={`flex-row flex-nowrap items-center gap-1 border border-border/60 bg-muted/60 p-1 ${round("control")}`}
        >
          {STEPS.map((step) => {
            const active = () => wizardStep() === step.id;
            const unlocked = () => canVisitStep(step.id);
            const done = () => isDone(step.id);
            return (
              <Tab
                accessibilityLabel={`np-step-${step.id}`}
                selected={active()}
                disabled={!unlocked()}
                onPress={() => goToStep(step.id)}
                class={`flex-row items-center gap-2 px-3 py-1.5 hover:bg-accent/60 ${round("chip")} ${FOCUS} ${DISABLED}`}
              >
                <Glyph
                  name={done() ? "Check" : step.icon}
                  size={GLYPH_SIZE.badge}
                  tone={active() ? "primary" : done() ? "success" : "neutral"}
                />
                <Text
                  class={`whitespace-nowrap text-xs font-medium ${
                    active() ? "text-foreground" : unlocked() ? "text-muted-foreground" : "text-muted-foreground/60"
                  }`}
                >
                  {`${step.id}. ${t(step.labelKey)}`}
                </Text>
              </Tab>
            );
          })}
        </Tabs>
      </View>

      {/* Active Step Body */}
      {wizardStep() === 1 ? (
        <StepGoal />
      ) : wizardStep() === 2 ? (
        createMode() === "app" ? <AppBriefStep /> : <ReverseSourceStep />
      ) : (
        <StepReview />
      )}

      {/* Fixed Footer */}
      <View class="shrink-0 gap-2 border-t border-border/60 pt-3.5">
        {stepError() !== null ? <ErrorBanner label="np-step-error" compact text={t(stepError()!)} /> : null}
        <View class="flex-row items-center justify-between gap-3">
          <ActionButton
            icon="ArrowLeft"
            label={t("setup.back")}
            accessibilityLabel={t("setup.back")}
            disabled={wizardStep() === 1 || saving()}
            onPress={prevStep}
          />
          {wizardStep() < 3 ? (
            <ActionButton
              primary
              icon="ArrowRight"
              label={t("setup.continue")}
              accessibilityLabel={t("setup.continue")}
              disabled={saving()}
              onPress={nextStep}
            />
          ) : (
            <ActionButton
              primary
              icon="Rocket"
              label={saving() ? t("np.createBusy") : t("np.create")}
              accessibilityLabel={t("np.create")}
              disabled={!canCreate()}
              onPress={createProject}
            />
          )}
        </View>
      </View>
    </View>
  );
}
