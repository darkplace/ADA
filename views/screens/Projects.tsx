import { Scroll, Text, View, cleanup, effect, host, signal } from "nsh";
import { Button, Input, Menu, MenuItem, Tab, Tabs } from "nsh/base";
import { goalIcon, goalLabel, targetLabel } from "./labels";
import { PermissionPicker, normalizePermissionMode } from "../ui/permission-picker";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, HintBox, IconButton, fullTip, round, scopedFit, Tip } from "../ui/kit";
import { CredentialBadges, CredentialRejectionPanel } from "../ui/credential";
import { Drawer } from "../ui/overlays";
import { Badge, CollapsibleSection, Count, EmptyState, ErrorBanner, Fact, FormError, SectionCard, SummaryLine, TonePanel } from "../ui/surfaces";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../glyph";
import { openProjectIdentity, ProjectIdentityMark, projectColorHex, projectColorSoft } from "../ui/project-identity";
import { fmtDate, fmtUsd, fmtWhen } from "../format";
import {
  addMutationHandler, animated, blankTask, clearPendingAgent, credentialBlocksModel, credentialSendMessage, credentialStatusTip, form, go, notice,
  openAfterCreate, openProjectCreate, openProjectEdit, openStudio, openTaskCreate,
  pendingAgent, projectTasks, saving, selectProject, selectedProject, setPendingAgent,
  settingNum, snapshot, submitForm, t, taskDraft, pairForDisplay,
} from "../store";
import { openPanel, centerWidth } from "../panels";
import { builderReady } from "../builder-backend";
import { openBuilderWorkspace } from "../builder-workspace";
import { appKind, kindLabel } from "../pipeline";
import { playProject, playResultFor, playing } from "../play";
import { pluginList } from "../plugins";
import { isEmptyModelSpecError, projectSpecView, requestProjectDelete, retryProjectSpec } from "../projectview";
import { usageProbe } from "../system-probes";
import type { ChainTarget, Project, Provider } from "../types";
import { failureFor, openPath } from "../fsopen";
import { ActionBrief } from "./ActionBrief";
import { AnalysesSection, UnknownsSection } from "./ProjectLedger";
import { NewProject } from "./NewProject";
import { ProjectDeleteDialog } from "./ProjectDelete";
import { ProjectForm } from "./ProjectForm";
import { ProjectIdeas } from "./ProjectIdeas";
import { AgentPicker, EffortPicker } from "./chat/Composer";
import { ProjectMedia } from "./ProjectMedia";
import { TargetEditor, boostersForGoal, openBoosterPanel } from "./TargetEditor";
import { TaskRowsCompact } from "./TaskRows";

export const INSPECTOR_SIDE_MIN = 800;

type ProjectTab = "tasks" | "build" | "assets";
const PROJECT_TABS: { id: ProjectTab; key: string }[] = [
  { id: "tasks", key: "project.tasks" },
  { id: "build", key: "builder.tab.build" },
  { id: "assets", key: "builder.tab.assets" },
];
const BUILDER_GOALS = ["reimplement", "recomp", "port", "create"];
const hasBuilder = (p: Project): boolean => BUILDER_GOALS.includes(p.goal);
const providerLabel = (id: string): string => snapshot().providers.find((p) => p.id === id)?.label ?? id;
const orNoModel = (model: string): string => (model === "" ? t("common.none") : model);
const isDefaultSpecialist = (runtime: string): boolean => runtime === "" || runtime === "default";
const runtimeLabelOf = (id: string): string =>
  snapshot().workspaceChoices?.runtimes.find((runtime) => runtime.id === id)?.label ??
  snapshot().providers.find((provider) => provider.id === id)?.label ??
  id;
const orchestratorOf = (p: Project): string => `${providerLabel(p.provider)} · ${orNoModel(p.model)}`;
const specialistOf = (p: Project): string => {
  const first = p.specialistTargets[0];
  if (first) {
    if (first.provider && first.engine !== "cli") return `${providerLabel(first.provider)} · ${orNoModel(first.model)}`;
    if (isDefaultSpecialist(first.runtime ?? "")) return `${t("common.default")} · ${orchestratorOf(p)}`;
    return `${runtimeLabelOf(first.runtime ?? "")} · ${orNoModel(first.model)}`;
  }
  if (isDefaultSpecialist(p.specialistRuntime)) return `${t("common.default")} · ${orchestratorOf(p)}`;
  return `${runtimeLabelOf(p.specialistRuntime)} · ${orNoModel(p.specialistModel)}`;
};
const projectRoot = (project: Project | null): string => (project?.sourceRoot || project?.folder) ?? "";
const heldLabel = (p: Project): string | null =>
  p.heldBy ? t("tui.project.heldBy").replace("{app}", t(p.heldBy.app === "tui" ? "tui.project.heldTui" : "tui.project.heldDesktop")).replace("{pid}", String(p.heldBy.pid)) : null;

const projectSaveError = signal<{ id: string; message: string } | null>(null);
let composerSaveIds = new Set<string>();

function specialistTargetPayload(target: ChainTarget): Record<string, unknown> {
  const payload: Record<string, unknown> = { model: target.model };
  if (target.runtime !== undefined && target.runtime !== "") payload.runtime = target.runtime;
  if (target.provider !== undefined && target.provider !== "") payload.provider = target.provider;
  if (target.effort !== undefined && target.effort !== "") payload.effort = target.effort;
  if (target.engine !== undefined && target.engine !== "") payload.engine = target.engine;
  if (target.source !== undefined && target.source !== "") payload.source = target.source;
  return payload;
}

function saveProjectPatch(p: Project, patch: Partial<{
  provider: string; model: string; orchestratorEffort: string; orchestratorChain: ChainTarget[];
  orchestratorRotate: boolean; specialistRuntime: string; specialistModel: string; specialistEffort: string; specialistChain: ChainTarget[];
  specialistRotate: boolean;
}>): void {
  const pair = pairForDisplay(patch.provider ?? p.provider, patch.model ?? p.model);
  const provider = pair.provider;
  const model = pair.model;
  try {
    host.post("ada.project.save", {
      id: p.id, name: p.name, goal: p.goal, targetKind: p.targetKind, targetPath: p.targetPath,
      provider, model,
      ...(patch.orchestratorEffort ?? p.orchestratorEffort ? { orchestratorEffort: patch.orchestratorEffort ?? p.orchestratorEffort } : {}),
      ...(patch.orchestratorChain ? { orchestratorChain: patch.orchestratorChain } : {}),
      ...(typeof (patch.orchestratorRotate ?? p.orchestratorRotate) === "boolean" ? { orchestratorRotate: patch.orchestratorRotate ?? p.orchestratorRotate } : {}),
      specialistRuntime: patch.specialistRuntime ?? p.specialistRuntime, specialistModel: patch.specialistModel ?? p.specialistModel,
      specialistEffort: patch.specialistEffort ?? p.specialistEffort,
      ...(patch.specialistChain ? { specialistChain: patch.specialistChain.map(specialistTargetPayload) } : {}),
      specialistRotate: patch.specialistRotate ?? p.specialistRotate,
      localModel: p.localModel, starterRequest: p.starterRequest, privateUseAcknowledged: p.privateUseAcknowledged,
    });
    composerSaveIds.add(p.id);
    if (patch.provider !== undefined || patch.model !== undefined) setPendingAgent("project", p.id, provider, model);
    const error = projectSaveError();
    if (error?.id === p.id) projectSaveError.set(null);
  } catch {
    composerSaveIds.delete(p.id);
    clearPendingAgent("project", p.id);
    projectSaveError.set({ id: p.id, message: t("work.error") });
  }
}

addMutationHandler((result) => {
  if (result.action !== "ada.project.save") return false;
  if (result.ok) {
    if (composerSaveIds.delete(result.id)) {
      const error = projectSaveError();
      if (error?.id === result.id) projectSaveError.set(null);
    }
    clearPendingAgent("project", result.id);
    return false;
  }
  if (composerSaveIds.size === 0) return false;
  const ids = [...composerSaveIds];
  composerSaveIds = new Set();
  projectSaveError.set({ id: ids[ids.length - 1]!, message: result.error !== "" ? result.error : t("work.error") });
  return true;
});

const activeTab = signal<ProjectTab>("tasks");
const drafts = signal<Record<string, string>>({});
const modes = signal<Record<string, string>>({});
const starting = signal<string | null>(null);
const advancedOpen = signal(false);
const packsOpen = signal(false);
const detailsOpen = signal(false);
const menuProject = signal<string | null>(null);
let composerNode: { focus(): void } | null = null;

/** Ctrl/Cmd+Shift+N: focuses the project task request composer once the project screen is open. */
export function focusProjectComposer(): void {
  activeTab.set("tasks");
  setTimeout(() => { try { composerNode?.focus(); } catch { /* Field not mounted */ } }, 40);
}

const requestOf = (p: Project): string => drafts()[p.id] ?? (projectTasks().length === 0 ? p.starterRequest : "");
const modeOf = (p: Project): string => normalizePermissionMode(modes()[p.id] ?? snapshot().choices.permissionDefault);

effect(() => {
  const id = starting();
  if (id !== null && form() === null && notice() !== null) {
    drafts.set({ ...drafts(), [id]: "" });
    starting.set(null);
  }
});

function projectAgentProvider(p: Project): Provider | null {
  const agent = pendingAgent("project", p.id) ?? { provider: p.provider, model: p.model };
  return snapshot().providers.find((row) => row.id === agent.provider) ?? null;
}

function projectCredentialBlocked(p: Project): boolean {
  const agent = pendingAgent("project", p.id) ?? { provider: p.provider, model: p.model };
  return credentialBlocksModel(projectAgentProvider(p), agent.model);
}

function startTask(p: Project, text?: string): void {
  const request = (text ?? requestOf(p)).trim();
  if (request === "" || saving() || (p.goal === "unlock" && !p.privateUseAcknowledged) || projectCredentialBlocked(p)) return;
  openTaskCreate(p.id);
  taskDraft.set({ ...blankTask(), request, permissionMode: modeOf(p) });
  starting.set(p.id);
  openAfterCreate.set(p.id);
  submitForm();
}

function Composer(props: { project: Project }) {
  cleanup(() => {
    composerNode = null;
  });
  const p = () => props.project;
  const agent = (): { provider: string; model: string } => {
    const project = p();
    return pendingAgent("project", project.id) ?? { provider: project.provider, model: project.model };
  };
  const saveError = (): { id: string; message: string } | null => {
    const current = projectSaveError();
    return current !== null && current.id === p().id ? current : null;
  };
  const providerRow = (): Provider | null => projectAgentProvider(p());
  const credentialBlocked = (): boolean => projectCredentialBlocked(p());
  const credentialHint = (): string =>
    credentialSendMessage(providerRow()) || t("providers.rejectedHint");
  const locked = (): boolean => saving() || heldLabel(p()) !== null;
  // Under ~560 px the pickers and the actions cannot share one row without crushing the model name.
  const stackedFooter = (): boolean => centerWidth() <= 560;
  return (
    <View class={`gap-3 border border-border/80 bg-card p-4 ${round("surface")}`} accessibilityLabel="project-composer">
      <Input
        accessibilityLabel="composer-request" ref={(node) => { composerNode = node; }} multiline value={requestOf(p())}
        onChange={(e) => drafts.set({ ...drafts(), [p().id]: e.value })} placeholder={t("ux.v2.projects.composerPlaceholder")} maxLength={snapshot().choices.limits.text}
        class={`min-h-24 w-full border border-border/80 bg-input px-3 py-2.5 text-sm text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
      />
      <View class="flex-row flex-wrap items-start justify-between gap-2" accessibilityLabel="composer-helpers">
        <View class="min-w-0 flex-1">
          <ProjectIdeas project={p()} request={requestOf(p())} onUse={(text) => drafts.set({ ...drafts(), [p().id]: text })} onStart={(text) => startTask(p(), text)} />
        </View>
      </View>
      {form()?.kind === "task" && form()?.mode === "create" ? <FormError /> : null}
      {saveError() === null ? null : <ErrorBanner label="project-save-error" text={saveError()?.message ?? ""} compact />}
      {credentialBlocked() && providerRow() !== null ? (
        <CredentialRejectionPanel provider={() => providerRow()!} label={`project-credential-rejected ${p().id}`} />
      ) : null}
      <View
        class={`border-t border-border/60 pt-3 ${stackedFooter() ? "flex-col items-stretch gap-2" : "flex-row flex-wrap items-center justify-between gap-3"}`}
        accessibilityLabel="composer-footer"
      >
        <View class={`${stackedFooter() ? "w-full" : "min-w-0 flex-1"} flex-row flex-wrap items-center gap-2`}>
          <AgentPicker
            provider={() => agent().provider}
            model={() => agent().model}
            effort={() => p().orchestratorEffort ?? "default"}
            disabled={locked}
            onSelect={(provider, model) => saveProjectPatch(p(), { provider, model })}
            registerShortcut={false}
            alignTop={false}
          />
          <EffortPicker
            provider={() => agent().provider}
            model={() => agent().model}
            effort={() => p().orchestratorEffort ?? "default"}
            disabled={locked}
            onSelect={(effort) => saveProjectPatch(p(), { orchestratorEffort: effort })}
            alignTop={false}
          />
          {providerRow() === null || (providerRow()!.credentialSource === undefined && providerRow()!.credentialState === undefined) ? null : (
            <CredentialBadges provider={() => providerRow()!} labelPrefix={`project ${p().id}`} />
          )}
        </View>
        <View class={`${stackedFooter() ? "w-full justify-end" : "shrink-0"} min-w-0 flex-row flex-wrap items-center gap-2`}>
          <PermissionPicker
            value={() => modeOf(p())}
            disabled={locked}
            compact
            placement="bottom"
            align="end"
            onChange={(mode, confirmed) => {
              if (mode === "auto" && !confirmed) return;
              modes.set({ ...modes(), [p().id]: mode });
            }}
          />
          <ActionButton icon="Play" label={t("common.start", "projects")} accessibilityLabel="composer-start" primary small hint={credentialBlocked() ? credentialHint() : undefined} disabled={requestOf(p()).trim() === "" || locked() || credentialBlocked() || (p().goal === "unlock" && !p().privateUseAcknowledged)} onPress={() => startTask(p())} />
        </View>
      </View>
    </View>
  );
}

function GoalNotice(props: { project: Project }) {
  const p = () => props.project;
  if (p().goal === "unlock") {
    return (
      <TonePanel tone="warning" icon="Unlock" label="project-private" title={t("project.privateUse")}>
        <View class="gap-1.5">
          <Text class="text-xs text-muted-foreground">{t("project.privateNotice").replace("{path}", `${p().folder}/patched`)}</Text>
          {p().privateUseAcknowledged ? null : (
            <View class="flex-row items-center gap-2" accessibilityLabel="project-private-blocked">
              <Glyph name="TriangleAlert" size={GLYPH_SIZE.action} tone="destructive" />
              <Text class="min-w-0 flex-1 text-xs text-destructive">{t("project.confirmPrivate")}</Text>
            </View>
          )}
        </View>
      </TonePanel>
    );
  }
  return p().goal === "malware" ? (
    <TonePanel tone="destructive" icon="ShieldAlert" label="project-malware" title={t("project.malware")}>
      <Text class="text-xs text-muted-foreground">{t("project.malwareNotice")}</Text>
    </TonePanel>
  ) : null;
}

function budgetSpentMessage(p: Project): string | null {
  const ledger = usageProbe()?.ledger;
  if (!ledger) return null;
  const monthly = ledger.monthlyCapUsd > 0 && ledger.totalUsd >= ledger.monthlyCapUsd;
  const prov = ledger.byProvider.find((row) => row.key === p.provider);
  const provSpent = prov !== undefined && (prov.capUsd ?? 0) > 0 && prov.costUsd >= (prov.capUsd ?? 0);
  if (!monthly && !provSpent) return null;
  const budget = monthly ? t("project.monthlyBudget") : t("project.providerBudget").replace("{provider}", prov?.label ?? t("settings.provider"));
  return t("project.budgetSpent").replace("{budget}", budget);
}

function ProjectSpecDetails(props: { project: Project }) {
  const spec = () => projectSpecView(props.project);
  const status = (): string =>
    spec().generating ? t("project.spec.generating") : spec().present ? t("project.spec.ready") : t("project.spec.missing");
  const rawError = (): string => (spec().error === "" ? t("project.spec.error") : (spec().error ?? ""));
  const friendlyError = (): boolean => {
    const error = spec().error;
    return error !== null && error !== "" && isEmptyModelSpecError(error);
  };
  return (
    <View class="gap-1.5 border-b border-border py-2" accessibilityLabel="project-spec-details">
      <View class="flex-row items-center gap-1.5">
        <Glyph name="FileText" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-muted-foreground">{t("project.spec.title")}</Text>
      </View>
      <Text class={`text-sm ${spec().present ? "text-foreground" : "text-muted-foreground"}`} accessibilityLabel="project-spec-status">{status()}</Text>
      {spec().present ? (
        <View class="gap-1">
          {spec().specPath !== "" ? (
            <View class="flex-row items-baseline gap-2">
              <Text class="shrink-0 text-xs text-muted-foreground">{t("project.spec.specPath")}</Text>
              <Tip tip={fullTip(spec().specPath)} class="min-w-0 flex-1">
                <Text class="truncate font-mono text-xs text-foreground" accessibilityLabel="project-spec-path">{spec().specPath}</Text>
              </Tip>
            </View>
          ) : null}
          {spec().adrPath !== "" ? (
            <View class="flex-row items-baseline gap-2">
              <Text class="shrink-0 text-xs text-muted-foreground">{t("project.spec.adrPath")}</Text>
              <Tip tip={fullTip(spec().adrPath)} class="min-w-0 flex-1">
                <Text class="truncate font-mono text-xs text-foreground" accessibilityLabel="project-spec-adr">{spec().adrPath}</Text>
              </Tip>
            </View>
          ) : null}
        </View>
      ) : null}
      {spec().error !== null ? (
        <View class="gap-1.5">
          <Tip tip={fullTip(rawError())} class="min-w-0">
            <Text class="line-clamp-2 text-xs text-muted-foreground" accessibilityLabel="project-spec-error">
              {friendlyError() ? t("project.spec.emptyModel") : rawError()}
            </Text>
          </Tip>
          {spec().present ? null : (
            <View class="flex-row">
              <ActionButton
                icon="RotateCw"
                label={t("project.spec.retry")}
                accessibilityLabel="project-spec-retry"
                hint={t("project.spec.retryHint")}
                small
                disabled={spec().generating}
                onPress={() => retryProjectSpec(props.project.id)}
              />
            </View>
          )}
        </View>
      ) : null}
    </View>
  );
}

function DetailsDrawer(props: { project: Project }) {
  const p = () => props.project;
  const held = () => heldLabel(p());
  const cost = () => projectTasks().reduce((sum, task) => sum + task.costUsd, 0);
  const reports = () => snapshot().analyses.filter((row) => row.projectId === p().id);
  const unknowns = () => snapshot().unknowns.filter((row) => row.projectId === p().id);
  const openUnknowns = () => unknowns().filter((row) => row.closedBy === null).length;
  const orchChoices = (): ChainTarget[] => (p().orchestratorTargets?.length ?? 0) > 0 ? p().orchestratorTargets! : [{ provider: p().provider, model: p().model, effort: p().orchestratorEffort ?? "default" }];
  const specChoices = (): ChainTarget[] => {
    if (p().specialistTargets.length > 0) {
      return p().specialistTargets.map((target) => ({
        runtime: target.runtime,
        model: target.model,
        effort: target.effort ?? undefined,
        engine: target.engine ?? (target.provider ? "api" : "cli"),
        provider: target.provider ?? undefined,
        source: target.source ?? undefined,
      }));
    }
    if (isDefaultSpecialist(p().specialistRuntime)) {
      return [{ runtime: "default", model: "", effort: p().specialistEffort, engine: "cli" }];
    }
    return [{ runtime: p().specialistRuntime, model: p().specialistModel, effort: p().specialistEffort, engine: "cli" }];
  };

  const credentialLine = (): string => credentialStatusTip(projectAgentProvider(p()));
  const summaryLines = (): [string, string][] => [
    [appKind(p()) !== null ? t("pipeline.projectType") : t("np.summary.target", "projectSummary"), appKind(p()) !== null ? kindLabel(appKind(p())!) : p().targetKind === "none" ? t("project.noTarget") : p().targetPath],
    [t("np.summary.goal"), goalLabel(p().goal)],
    [t("np.summary.orchestrator"), orchestratorOf(p())],
    [t("np.summary.specialist"), specialistOf(p())],
    [t("np.summary.builder"), hasBuilder(p()) ? `${t("settings.tab.builder")} · ${builderReady() ? t("common.ready", "project") : t("common.notReady", "project")}` : t("common.none")],
    [t("project.tasks"), String(projectTasks().length)],
    [t("task.cost", "taskList"), fmtUsd(cost())],
    [t("settings.taskCap"), settingNum("budgetTaskUsd") > 0 ? fmtUsd(settingNum("budgetTaskUsd")) : "—"],
    [t("project.reports"), String(reports().length)],
    [t("project.unknowns"), unknowns().length === 0 ? "0" : `${openUnknowns()}/${unknowns().length}`],
    [t("settings.updated"), fmtDate(p().updatedAt)],
  ];

  return (
    <Drawer open={detailsOpen()} testID="project-details-sheet" title={t("plugins.details")} titleAccessibilityLabel="project-details-title" closeLabel="project-details-close" width={480} onClose={() => detailsOpen.set(false)}>
      {detailsOpen() ? (
        <Scroll class="min-h-0 flex-1" contentClass="gap-4 pb-4" accessibilityLabel="project-details-scroll">
          <SectionCard header="plain" label="project-summary" title={t("np.summary.title")} action={<Badge text={held() !== null ? t("project.held") : t("common.ready", "project")} tone={held() !== null ? "warning" : "success"} icon={held() !== null ? "Lock" : "Check"} label="project-ready" />}>
            <View class="gap-2 p-4">
              {held() ? <Text class="text-xs text-warning" accessibilityLabel="project-held">{held()!}</Text> : null}
              {summaryLines().map(([label, value]) => <SummaryLine label={label} value={value} />)}
              {credentialLine() === "" ? null : <SummaryLine label={t("credentials.source.title")} value={credentialLine()} />}
              <Fact layout="stacked" icon="Folder" label={t("panel.work")} value={p().folder ?? ""} />
              <Fact layout="stacked" label={t("project.localModel")} value={p().localModel} />
              <ProjectSpecDetails project={p()} />
            </View>
          </SectionCard>
          <AnalysesSection />
          <UnknownsSection />
          <CollapsibleSection title={t("np.advanced.title", "projects")} icon="Cpu" info={t("project.modelInfo")} label="project-advanced" triggerLabel="project-advanced-toggle" open={advancedOpen()} onOpenChange={(next) => advancedOpen.set(next)} contentClass="gap-3 border-t border-border/60 p-4">
            <View class="gap-3" accessibilityLabel="project-advanced-body">
              <TargetEditor role="orchestrator" choices={orchChoices()} mode={p().orchestratorRotate === true ? "rotate" : "fixed"} defaultCli={p().specialistRuntime} defaultEffort={p().orchestratorEffort ?? "default"} onChange={(next) => { const first = next[0]; saveProjectPatch(p(), { orchestratorChain: next, ...(first?.provider ? { provider: first.provider } : {}), ...(first?.model !== undefined ? { model: first.model } : {}), ...(first?.effort ? { orchestratorEffort: first.effort } : {}) }); }} onModeChange={(m) => saveProjectPatch(p(), { orchestratorRotate: m === "rotate" })} />
              <View class="border-t border-border/60 pt-3">
                <TargetEditor role="specialist" choices={specChoices()} mode={p().specialistRotate ? "rotate" : "fixed"} defaultCli={p().specialistRuntime} defaultEffort={p().specialistEffort} onChange={(next) => {
                  const first = next[0];
                  if (!first) return;
                  const nextRuntime = isDefaultSpecialist(first.runtime ?? "") ? "default" : (first.runtime ?? p().specialistRuntime);
                  saveProjectPatch(p(), {
                    specialistChain: next,
                    specialistRuntime: nextRuntime,
                    specialistModel: nextRuntime === "default" ? "" : first.model,
                    specialistEffort: nextRuntime === "default" ? "default" : (first.effort ?? p().specialistEffort),
                  });
                }} onModeChange={(m) => saveProjectPatch(p(), { specialistRotate: m === "rotate" })} />
              </View>
            </View>
          </CollapsibleSection>
        </Scroll>
      ) : null}
    </Drawer>
  );
}

function ProjectHeader(props: { project: Project }) {
  const fit = scopedFit();
  const p = () => props.project;
  const held = () => heldLabel(p());
  const stacked = (): boolean => centerWidth() < 720;
  const subtitlePath = () => (appKind(p()) !== null ? projectRoot(p()) : p().targetKind === "none" ? t("project.noTarget") : p().targetPath);
  const kindText = () => (appKind(p()) !== null ? kindLabel(appKind(p())!) : p().targetKind === "none" ? t("project.noTarget") : targetLabel(p().targetKind));

  return (
    <View class="min-w-0 border-b border-border/60 px-6 py-5" accessibilityLabel="project-header">
      <View class="mx-auto max-w-4xl gap-3">
        <View class={stacked() ? "flex-col items-stretch gap-3" : "flex-row items-center justify-between gap-4"}>
          <View class="min-w-0 flex-1 flex-row items-center gap-3">
            <Tip tip={<HintBox text={t("project.changeIcon")} />}>
              <Button
                accessibilityLabel={`project-identity-avatar ${p().id}`}
                onPress={() => openProjectIdentity(p().id)}
                class={`relative size-12 shrink-0 items-center justify-center border border-border/70 hover:bg-accent hover:ring-2 hover:ring-primary/40 active:bg-accent/80 ${projectColorHex(p().color) === "" ? "bg-primary/10" : ""} ${animated() ? "transition-colors" : ""} ${round("card")} ${FOCUS} ${DISABLED}`}
                style={{ backgroundColor: projectColorSoft(p().color) }}
              >
                <ProjectIdentityMark icon={p().icon} color={p().color} size={24} selected />
                <View class={`absolute -bottom-1 -end-1 size-4 items-center justify-center border border-border bg-card ${round("chip")}`}>
                  <Glyph name="Pencil" size={GLYPH_SIZE.mark} tone="neutral" />
                </View>
              </Button>
            </Tip>
            <View class="min-w-0 flex-1 gap-1">
              <Tip tip={fullTip(p().name)} class="min-w-0 self-start"><Text class="line-clamp-1 text-xl font-semibold tracking-tight text-foreground" accessibilityLabel="project-name" ref={fit("projects:title")}>{p().name}</Text></Tip>
              <View class="min-w-0 flex-row items-center gap-1.5 overflow-hidden">
                <Text class="shrink-0 text-sm text-muted-foreground" accessibilityLabel={appKind(p()) !== null ? "project-app-kind" : "project-target-kind"}>{kindText()}</Text>
                <Text class="shrink-0 text-sm text-muted-foreground/60">{"·"}</Text>
                <Text class="shrink-0 text-sm text-muted-foreground" accessibilityLabel="project-goal">{goalLabel(p().goal)}</Text>
                {subtitlePath() !== "" && subtitlePath() !== kindText() ? <Text class="shrink-0 text-sm text-muted-foreground/60">{"·"}</Text> : null}
                {subtitlePath() !== "" && subtitlePath() !== kindText() ? (
                  <Tip tip={fullTip(subtitlePath())} class="min-w-0 flex-1"><Text class="truncate font-mono text-xs text-muted-foreground" accessibilityLabel="project-path">{subtitlePath()}</Text></Tip>
                ) : null}
              </View>
            </View>
            <ActionButton
              icon="Palette"
              label={t("project.iconColor")}
              accessibilityLabel="project-identity-open"
              hint={t("project.changeIcon")}
              small
              onPress={() => openProjectIdentity(p().id)}
            />
          </View>
          <ActionToolbar class="shrink-0 flex-row flex-wrap items-center gap-1">
            <ActionToolbarGroup class="flex-row items-center gap-1">
              <ActionButton icon="Info" label={t("plugins.details")} accessibilityLabel="project-details-open" small onPress={() => detailsOpen.set(true)} />
            </ActionToolbarGroup>
            <ActionToolbarSeparator />
            <ActionToolbarGroup class="flex-row items-center gap-1">
              <IconButton icon="FolderOpen" label="project-open-folder" hint={t("common.openFolder")} disabled={projectRoot(p()) === ""} onPress={() => openPath("projects", projectRoot(p()))} />
              <IconButton icon="Play" label="project-play" hint={t("builder.play")} tone="success" disabled={playing() !== null || held() !== null} onPress={() => playProject(p().id)} />
              <Tip tip={fullTip(t("task.showMore"))}>
                <Menu open={menuProject() === p().id} onOpenChange={(e) => menuProject.set(e.open ? p().id : null)} align="end" popupClass={`min-w-48 gap-1 border border-border bg-popover p-1 ${round("control")}`} trigger={<Button accessibilityLabel="project-menu" class={`size-8 items-center justify-center hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}><Glyph name="Ellipsis" size={GLYPH_SIZE.action} tone="neutral" /></Button>}>
                  <MenuItem accessibilityLabel={t("asset.category.edit")} class={`flex-row items-center gap-2 px-3 py-2 hover:bg-accent ${round("control")}`} onSelect={() => { menuProject.set(null); openProjectEdit(p().id); }}><Glyph name="Pencil" size={GLYPH_SIZE.action} tone="neutral" /><Text class="text-sm text-popover-foreground">{t("asset.category.edit")}</Text></MenuItem>
                  <MenuItem accessibilityLabel={`project-change-icon ${p().id}`} class={`flex-row items-center gap-2 px-3 py-2 hover:bg-accent ${round("control")}`} onSelect={() => { menuProject.set(null); openProjectIdentity(p().id); }}><Glyph name="Palette" size={GLYPH_SIZE.action} tone="neutral" /><Text class="text-sm text-popover-foreground">{t("project.changeIcon")}</Text></MenuItem>
                  <MenuItem accessibilityLabel={t("task.tabs")} class={`flex-row items-center gap-2 px-3 py-2 hover:bg-accent ${round("control")}`} onSelect={() => { menuProject.set(null); go("tasks"); }}><Glyph name="ListTodo" size={GLYPH_SIZE.action} tone="neutral" /><Text class="text-sm text-popover-foreground">{`${t("task.tabs")} (${p().taskCount})`}</Text></MenuItem>
                  <MenuItem accessibilityLabel="project-delete" disabled={held() !== null} class={`flex-row items-center gap-2 px-3 py-2 text-destructive hover:bg-destructive/10 ${DISABLED} ${round("control")}`} onSelect={() => { menuProject.set(null); requestProjectDelete(p().id); }}><Glyph name="Trash2" size={GLYPH_SIZE.action} tone="destructive" /><Text class="text-sm text-destructive">{t("project.delete")}</Text></MenuItem>
                </Menu>
              </Tip>
            </ActionToolbarGroup>
          </ActionToolbar>
        </View>
        {failureFor("projects", projectRoot(p())) ? <ErrorBanner label="project-open-error" text={failureFor("projects", projectRoot(p())) ?? ""} compact /> : null}
        {playResultFor(p().id)?.kind === "error" ? <ErrorBanner label="project-play-error" text={playResultFor(p().id)?.text ?? ""} compact /> : null}
        {playResultFor(p().id)?.kind === "running" ? <View class={`flex-row items-center gap-2 border border-border/70 px-3 py-1.5 ${round("control")}`} accessibilityLabel="project-play-notice"><Glyph name="Loader2" size={GLYPH_SIZE.action} tone="primary" /><Text class="min-w-0 flex-1 text-sm text-foreground">{playResultFor(p().id)?.text ?? ""}</Text></View> : null}
        <Tabs orientation="horizontal" indicatorClass="bottom-0 h-0.5 rounded-full bg-primary" class="flex-row flex-nowrap gap-2 pt-1" accessibilityLabel="project-tabs">
          {PROJECT_TABS.map((item) => {
            const active = () => activeTab() === item.id;
            const count = () => (item.id === "tasks" ? projectTasks().length : 0);
            return (
              <Tab accessibilityLabel={`project-tab ${item.id}`} selected={active()} onPress={() => activeTab.set(item.id)} class={`flex-row items-center gap-1.5 px-3 py-2 hover:bg-accent/50 ${FOCUS} ${DISABLED} ${round("control")}`}>
                <Text class={active() ? "text-sm font-medium text-foreground" : "text-sm text-muted-foreground"}>{t(item.key)}</Text>
                {count() > 0 ? <Count icon="ListTodo" text={String(count())} label="project-tasks-count" /> : null}
              </Tab>
            );
          })}
        </Tabs>
      </View>
    </View>
  );
}

function BuildTab(props: { project: Project }) {
  const p = () => props.project;
  const boosters = () => boostersForGoal(p().goal);
  const notes = () =>
    pluginList()
      .filter((plugin) => plugin.enabled && (plugin.promptEntries?.length ?? 0) > 0)
      .flatMap((plugin) => (plugin.promptEntries ?? []).filter((e) => (e.goal === p().goal || e.goal === "any") && (e.targetKind === p().targetKind || e.targetKind === "any")).map((entry) => ({ pluginName: plugin.name, entry })));

  return (
    <View class="gap-5" accessibilityLabel="project-build-tab">
      <View class={`gap-3 border border-border/70 bg-card p-5 ${round("surface")}`} accessibilityLabel="project-builder">
        <View class="flex-row flex-wrap items-center justify-between gap-3">
          <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
            <GlyphTile name="Hammer" tone="primary" small />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-base font-semibold text-foreground">{t("settings.tab.builder")}</Text>
              <Text class="text-xs text-muted-foreground">{t("ux.rebuild.builderSubtitle")}</Text>
            </View>
          </View>
          <Badge text={builderReady() ? t("common.ready", "project") : t("common.notReady", "project")} tone={builderReady() ? "ok" : "neutral"} />
        </View>
        <View class="flex-row flex-wrap items-center gap-2 border-t border-border/60 pt-3">
          <ActionButton icon="Hammer" label={t("common.open")} accessibilityLabel="project-builder-open" primary onPress={() => openBuilderWorkspace()} />
          {appKind(p()) !== null ? <ActionButton icon="ListTodo" label={t("panel.plan")} accessibilityLabel="project-pipeline" onPress={() => openPanel("task-plan")} /> : null}
        </View>
      </View>
      {appKind(p()) !== null && p().brief ? (
        <View class="gap-1.5 border-b border-border/60 pb-4">
          <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("builder.brief")}</Text>
          <Text class="text-sm leading-relaxed text-foreground">{p().brief!}</Text>
        </View>
      ) : (
        <View class="gap-2 border-b border-border/60 pb-4" accessibilityLabel="project-brief">
          <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("np.action.what")}</Text>
          <ActionBrief goal={p().goal} boosters={boosters()} onOpenPlugin={(plugin) => openBoosterPanel(plugin)} />
        </View>
      )}
      {boosters().length > 0 ? (
        <View class="gap-2" accessibilityLabel="project-boosters">
          <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("project.boosters")}</Text>
          <View class="flex-row flex-wrap gap-2">
            {boosters().map((b) => (
              <View class={`min-w-56 flex-1 gap-2 border border-border/70 bg-card p-3 ${round("card")}`} accessibilityLabel={`project-booster ${b.id}`}>
                <Text class="text-sm font-medium text-foreground">{b.name}</Text>
                {b.description ? <Text class="line-clamp-2 text-xs text-muted-foreground">{b.description}</Text> : null}
                {b.hasPanel ? <View class="items-start"><ActionButton small icon="LayoutDashboard" label={t("plugins.openPanel")} accessibilityLabel={`project-booster-open ${b.id}`} onPress={() => openBoosterPanel(b)} /></View> : null}
              </View>
            ))}
          </View>
        </View>
      ) : null}
      {notes().length > 0 ? (
        <CollapsibleSection title={t("project.promptPacks")} icon="BookOpen" label="project-prompt-packs" triggerLabel="project-prompt-packs-toggle" open={packsOpen()} onOpenChange={(next) => packsOpen.set(next)} badge={<Badge text={String(notes().length)} tone="neutral" label="project-prompt-packs-count" />} contentClass="max-h-56 gap-2 border-t border-border/60 p-4">
          {notes().map(({ pluginName, entry }) => (
            <View class={`border border-border/70 bg-background/40 p-2.5 ${round("control")}`}>
              <View class="flex-row items-center gap-2">
                <Badge text={entry.kind} tone="neutral" />
                <Tip tip={fullTip(entry.name ?? entry.file)} class="min-w-0 flex-1"><Text class="min-w-0 truncate text-xs font-medium text-foreground">{entry.name ?? entry.file}</Text></Tip>
                <Text class="shrink-0 text-xs text-muted-foreground">{pluginName}</Text>
              </View>
              {entry.description ? <Text class="mt-1 line-clamp-2 text-xs text-muted-foreground">{entry.description}</Text> : null}
            </View>
          ))}
        </CollapsibleSection>
      ) : null}
    </View>
  );
}

function EmptyHome() {
  const recent = () => snapshot().projects.slice().sort((a, b) => b.updatedAt - a.updatedAt).slice(0, 6);
  return (
    <View class="mx-auto w-full max-w-4xl gap-6 px-6 py-10" accessibilityLabel="project-inspector-empty">
      <EmptyState icon="FolderKanban" text={snapshot().projects.length === 0 ? t("nav.noProjects") : t("builder.noProject")} help={t("ux.v2.projects.emptySubtitle")} label={snapshot().projects.length === 0 ? "projects-empty" : "projects-none-selected"} action={{ label: t("nav.newProject"), icon: "Plus", accessibilityLabel: "projects-empty-new", onPress: openProjectCreate }} />
      {recent().length > 0 ? (
        <View class="gap-2" accessibilityLabel="projects-recent">
          <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("asset.recent")}</Text>
          <View class="flex-row flex-wrap gap-2">
            {recent().map((proj) => (
              <Button accessibilityLabel={`project ${proj.name}`} onPress={() => selectProject(proj.id)} class={`min-w-60 flex-1 gap-1.5 border border-border bg-card p-3 hover:bg-accent ${round("card")} ${FOCUS} ${DISABLED}`}>
                <View class="flex-row items-center gap-2"><GlyphTile name={goalIcon(proj.goal)} tone="primary" small /><Text class="line-clamp-1 min-w-0 flex-1 text-sm font-medium text-foreground">{proj.name}</Text></View>
                <View class="flex-row items-center justify-between gap-2"><Text class="text-xs text-muted-foreground">{`${proj.taskCount} ${t("usage.tasks")}`}</Text><Text class="text-xs text-muted-foreground">{fmtWhen(proj.updatedAt, t)}</Text></View>
              </Button>
            ))}
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function Projects() {
  const editing = () => form()?.kind === "project";
  const creating = () => form()?.kind === "project" && form()?.mode === "create";
  const p = selectedProject;
  const budgetMsg = () => (p() === null ? null : budgetSpentMessage(p()!));

  return (
    <View class="min-h-0 min-w-0 flex-1" accessibilityLabel="projects-screen">
      <View class="min-h-0 min-w-0 flex-1 overflow-hidden rounded-(--radius) border border-border/80 bg-card/40" accessibilityLabel="projects-pane">
        {creating() ? <NewProject /> : editing() ? <Scroll class="min-h-0 flex-1" contentClass="gap-1 p-6"><ProjectForm /></Scroll> : (
          <Scroll class="min-h-0 flex-1" contentClass="gap-0">
            <View class="min-w-0" accessibilityLabel="project-inspector">
              {p() === null ? <EmptyHome /> : (
                <View class="min-w-0">
                  <ProjectHeader project={p()!} />
                  <View class="mx-auto w-full max-w-4xl gap-6 px-6 py-6">
                    {activeTab() === "tasks" ? (
                      <View class="gap-6" accessibilityLabel="project-tasks">
                        {budgetMsg() ? <TonePanel tone="warning" icon="ShieldAlert" label="project-budget-spent" title={budgetMsg()!} /> : null}
                        <GoalNotice project={p()!} />
                        <Composer project={p()!} />
                        {projectTasks().length === 0 ? <EmptyState icon="ListTodo" text={t("project.noTasks")} label="project-tasks-empty" action={{ label: t("project.newTask"), icon: "Plus", accessibilityLabel: "project-tasks-empty-new", onPress: focusProjectComposer }} /> : <TaskRowsCompact />}
                      </View>
                    ) : activeTab() === "build" ? <BuildTab project={p()!} /> : (
                      <View class="gap-4" accessibilityLabel="project-assets-tab">
                        <ProjectMedia projectId={p()!.id} />
                        <View class="flex-row flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-4">
                          <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{t("ux.v2.studio.subtitle")}</Text>
                          <ActionButton icon="Sparkles" label={t("ux.v2.studio.openViewer")} accessibilityLabel="project-open-studio" primary onPress={() => openStudio("media")} />
                        </View>
                      </View>
                    )}
                  </View>
                  <DetailsDrawer project={p()!} />
                </View>
              )}
            </View>
          </Scroll>
        )}
      </View>
      <ProjectDeleteDialog />
    </View>
  );
}
