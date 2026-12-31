import { signal, Text, View, type JSX } from "nsh";
import { Button } from "nsh/base";
import { modelEffortsFor, pairForDisplay, pairModelValid, saveSettings, settings, settingBool, settingsSection, settingStr, snapshot, t } from "../../store";
import type { ChainTarget } from "../../types";
import { addTarget, chain, changeTarget, moveTarget, orderedProviders, providerModels, removeTarget, runtimeModels, specialistTab, type Role } from "../../workspace";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { ChipGroup, CommitField, SearchField, SegmentedTabs, Switch, modelOptions } from "../../ui/inputs";
import { IconButton, DISABLED, FOCUS, fullTip, round, Tip } from "../../ui/kit";
import { CollapsibleSection, EmptyNote, ErrorBanner, Row, SectionCard } from "../../ui/surfaces";
import { SettingNumber, SettingSwitch } from "./controls";
import { RuntimeHealthPanel } from "./RuntimeHealth";
import { fetchProviderModels, providerModelsBusy, providerModelsError, providerModelsMap, refreshRuntimeHealth, runtimeHealthBusy, runtimeHealthError, runtimeHealthMap } from "../../wave4";
import { ModelSearchSelect, SpecialistModelFields } from "./MainModels";
import { effortLabel, resolveEffort } from "../../ui/effort";

const button = `h-8 inline-flex flex-row items-center justify-center border border-border px-3 hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`;
/** Searchable catalog picker. The closed row stays compact even for the 55-model catalog. */
function Picker(props: { id: string; label: string; value: string; options: {value:string;label:string}[]; onChange: (v:string)=>void }) {
  const expanded = signal(false); const query = signal("");
  return <View class="gap-0">
    <Row label={props.label}>
      <Button accessibilityLabel={props.id} expanded={expanded()} onPress={() => expanded.set(!expanded())} class={`${button} max-w-full min-w-0`}><Text class="min-w-0 truncate text-xs text-primary">{`${props.options.find(o=>o.value===props.value)?.label ?? (props.value || "—")} ▾`}</Text></Button>
    </Row>
    {expanded() ? <View class="gap-2 border-t border-border/50 bg-background/30 px-5 py-3.5">
      <View class="flex-row">
        <SearchField label={`${props.id} search`} value={query()} onChange={(value) => query.set(value)} placeholder={t("motores.chooseTarget")} />
      </View>
      <ChipGroup field={props.id} value={props.value} options={props.options.filter(o=>o.label.toLowerCase().includes(query().toLowerCase()))} onChange={v=>{props.onChange(v); expanded.set(false);query.set("");}} start />
    </View> : null}
  </View>;
}
const opts = (ids: readonly string[]) => ids.map(value => ({value,label:value}));
function TargetFields(props: { role: Role; index: number; target: ChainTarget }) {
  const target = () => props.target;
  const id = (field: string) => `${props.role} ${props.index + 1} ${field}`;
  const specialist = props.role === "specialist";
  const update = (patch: Partial<ChainTarget>) => changeTarget(props.role, props.index, {...target(),...patch});
  const destinations = () => {
    const providers = orderedProviders().map(p=>({value:`api:${p.id}`,label:p.label}));
    if (!providers.some((row) => row.value === "api:local")) providers.unshift({ value: "api:local", label: t("integrations.local.engine") });
    return [
      ...(specialist ? [{ value: "default", label: t("common.default") }] : []),
      ...providers,
      ...(snapshot().workspaceChoices?.runtimes ?? []).map(r=>({value:`cli:${r.id}`,label:r.label ?? r.id})),
    ];
  };
  const destination = () => {
    const tgt = target();
    const runtime = tgt.runtime ?? "";
    if (!specialist) return runtime && tgt.engine !== "api" ? `cli:${runtime}` : `api:${tgt.provider ?? ""}`;
    if (tgt.engine === "api" && tgt.provider) return `api:${tgt.provider}`;
    if (runtime === "" || runtime === "default") return tgt.provider ? `api:${tgt.provider}` : "default";
    return `cli:${runtime}`;
  };
  const isDefaultDest = (): boolean => specialist && destination() === "default";
  const models = () => {
    const dest = destination();
    if (dest === "default") return [];
    if (dest.startsWith("cli:")) {
      const runtime = target().runtime ?? "";
      return [...runtimeModels(runtime), ...(runtimeHealthMap()[runtime]?.models ?? [])];
    }
    return [...providerModels(target().provider ?? ""), ...(providerModelsMap()[target().provider ?? ""] ?? [])];
  };
  const catalogEmpty = (): boolean => destination().startsWith("cli:") && models().length === 0;
  const cliDetail = (): string => (destination().startsWith("cli:") ? (runtimeHealthMap()[target().runtime ?? ""]?.detail ?? "") : "").trim();
  const inheritedOrchestrator = (): string => {
    const provider = settingStr("provider") || snapshot().selectedProvider;
    const model = settingStr("model") || snapshot().selectedModel;
    const pair = pairForDisplay(provider, model);
    if (pair.provider === "" && pair.model === "") return t("common.none");
    if (pair.provider === "") return pair.model;
    return `${pair.provider} · ${pair.model === "" ? t("common.none") : pair.model}`;
  };
  /** The model the row shows: a foreign half for a closed provider is an honest empty model. */
  const pairedModel = (): string =>
    destination().startsWith("cli:") ? target().model : pairForDisplay(target().provider ?? "", target().model).model;
  const modelsBusy = (): boolean => {
    if (destination() === "default") return false;
    return destination().startsWith("cli:")
      ? runtimeHealthBusy()[target().runtime ?? ""] === true
      : providerModelsBusy()[target().provider ?? ""] === true;
  };
  const modelsError = (): string | null => {
    if (destination() === "default") return null;
    return destination().startsWith("cli:")
      ? runtimeHealthError()
      : (providerModelsError()[target().provider ?? ""] ?? null);
  };
  const detectModels = (): void => {
    if (destination() === "default") return;
    if (destination().startsWith("cli:")) {
      const runtime = target().runtime ?? "";
      if (runtime === "" || runtime === "default" || runtimeHealthBusy()[runtime] === true) return;
      refreshRuntimeHealth(runtime);
      return;
    }
    const provider = target().provider ?? "";
    if (provider === "" || providerModelsBusy()[provider] === true) return;
    fetchProviderModels(provider);
  };
  const efforts = (): string[] => {
    if (isDefaultDest()) return [];
    const key = target().runtime && target().engine !== "api" ? (target().runtime ?? "") : (target().provider ?? "");
    const raw = modelEffortsFor(key, pairedModel());
    return raw.length === 0 ? [] : ["default", ...raw.filter((level) => level !== "default")];
  };
  const effortValue = (): string => resolveEffort(target().effort ?? "default", efforts());
  const setDestination = (value: string) => {
    if (specialist && value === "default") {
      changeTarget(props.role, props.index, { runtime: "default", model: "", engine: "cli" });
      return;
    }
    const [engine, dest] = value.split(":");
    if (!dest || (engine === "cli" && dest === "default")) return;
    // Changing destination invalidates the model: no defaultModel or first entry is auto-picked.
    if (engine === "cli") {
      changeTarget(props.role,props.index,{...target(), runtime:dest,model:"", ...(specialist ? {engine:"cli"} : {provider:settingStr("provider")})});
    } else {
      if (specialist) {
        const runtime = [target().runtime, settingStr("specialistRuntime"), ...snapshot().choices.specialistRuntimes]
          .find((row) => row !== undefined && row !== "" && row !== "default") ?? "claude";
        changeTarget(props.role, props.index, { ...target(), provider: dest, model: "", engine: "api", runtime });
      } else {
        changeTarget(props.role, props.index, { ...target(), provider: dest, model: "" });
      }
    }
  };
  const emptyState = (): JSX.Element => {
    const cli = destination().startsWith("cli:");
    return <EmptyNote padded text={t("providers.noModels")} detail={cli ? cliDetail() : ""} />;
  };
  const emptyNote = (): JSX.Element => {
    const detail = cliDetail();
    return (
      <EmptyNote
        label={`${id("model")}-empty`}
        text={t("providers.noModels")}
        detail={detail}
      />
    );
  };
  return <View class="gap-0" accessibilityLabel={id("editor")}>
    <Picker id={id("destination")} label={t("motores.catalog")} value={destination()} options={destinations()} onChange={setDestination} />
    <Row label={t("settings.model")}>
      {isDefaultDest() ? (
        <View class="min-w-0 w-64 max-w-full">
          <Text class="line-clamp-1 min-w-0 text-xs text-foreground" accessibilityLabel={id("model")}>
            {inheritedOrchestrator()}
          </Text>
        </View>
      ) : (
      <View class="min-w-0 w-64 max-w-full flex-col gap-2">
        <View class="min-w-0 flex-row items-center gap-1.5">
          <View class="min-w-0 flex-1">
            <ModelSearchSelect
              id={id("model")}
              value={pairedModel()}
              options={modelOptions([models()], pairedModel() !== "" ? pairedModel() : undefined).map((option) => ({ value: option.value, title: option.label }))}
              placeholder={t("integrations.local.modelPlaceholder")}
              empty={emptyState()}
              onOpen={detectModels}
              onChange={(model) => {
                if (!destination().startsWith("cli:") && model !== "" && !pairModelValid(target().provider ?? "", model)) return;
                update({ model });
                if (!destination().startsWith("cli:")) detectModels();
              }}
            />
          </View>
          <IconButton
            icon="RefreshCw"
            label={`${id("model")}-load-models`}
            hint={t("providers.loadModels")}
            disabled={modelsBusy()}
            onPress={detectModels}
            boxClass="size-8"
          />
        </View>
        {catalogEmpty() ? emptyNote() : null}
        {modelsBusy() ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel={`${id("model")}-models-busy`}>
            {t("integrations.local.working")}
          </Text>
        ) : null}
        {modelsError() === null ? null : <ErrorBanner compact label={`${id("model")}-models-error`} text={modelsError()!} />}
      </View>
      )}
    </Row>
    {!isDefaultDest() && efforts().length ? <Row label={t("settings.effort")} stacked>
      <ChipGroup field={id("effort")} value={effortValue()} options={efforts().map((value) => ({ value, label: effortLabel(value) }))} onChange={effort=>update({effort})} start />
    </Row> : null}
    {isDefaultDest() ? null : <Row label={t("runtime.account")}>
      <CommitField label={id("account")} value={target().account ?? ""} width="w-64 max-w-full" onCommit={account=>{const c={...target()}; if(account)c.account=account;else delete c.account;changeTarget(props.role,props.index,c);}} />
    </Row>}
    {specialist && target().engine === "api" ? <Row label={t("settings.baseUrl")}>
      <CommitField label={id("baseUrl")} value={target().baseUrl ?? ""} width="w-64 max-w-full" validate={v=>!v || /^https?:\/\/\S+$/.test(v) ? null : t("settings.baseUrl")} onCommit={baseUrl=>{const c={...target()};if(baseUrl)c.baseUrl=baseUrl;else delete c.baseUrl;changeTarget(props.role,props.index,c);}} />
    </Row> : null}
    {target().runtime === "codex" && target().engine !== "api" ? <>
      <Row label={t("chain.codexSource")}><ChipGroup field={id("source")} value={target().source ?? "chatgpt"} options={opts((snapshot().workspaceChoices?.sources ?? []).filter(s=>!specialist || s!=="custom"))} onChange={source=>{
        // A custom endpoint needs its URL in the same validated save; edit both as a draft below.
        {const c={...target(),source};delete c.baseUrl;changeTarget(props.role,props.index,c);}
      }} /></Row>
      {specialist ? <CustomSource role={props.role} index={props.index} target={target()} /> : null}
    </> : null}
  </View>;
}
function CustomSource(props: {role:Role;index:number;target:ChainTarget}) {
  return <Row label={`${t("chain.codexSource")} · custom`} help={t("settings.baseUrl")}>
    <CommitField label={`${props.role} ${props.index+1} baseUrl`} value={props.target.baseUrl ?? ""} width="w-64 max-w-full" validate={v=>/^https?:\/\/\S+$/.test(v) ? null : t("settings.baseUrl")} onCommit={baseUrl=>changeTarget(props.role,props.index,{...props.target,source:"custom",baseUrl})} />
  </Row>;
}
export function ChainEditor(props: {role:Role}) {
  const edit = signal<number | null>(null);
  return <SectionCard title={`${props.role==="orchestrator" ? t("motores.orchestrator") : t("builder.backend")} · ${t("settings.chain")}`} icon="network">
    <Row label={t("chain.rotate")} inline><Switch accessibilityLabel={`${props.role} rotate`} checked={settingBool(`${props.role}Rotate`)} onChange={checked=>saveSettings({[`${props.role}Rotate`]:checked})} /></Row>
    {chain(props.role).map((target,i)=>{
      const defaultSpecialist = props.role === "specialist" && (target.runtime === "default" || target.runtime === "");
      const inheritedPair = pairForDisplay(snapshot().selectedProvider, snapshot().selectedModel);
      const inherited = `${inheritedPair.provider || "—"} · ${inheritedPair.model === "" ? t("common.none") : inheritedPair.model}`;
      const targetModel = target.engine === "api" || (!target.runtime && target.provider)
        ? pairForDisplay(target.provider ?? "", target.model).model
        : target.model;
      const label = defaultSpecialist ? `${t("common.default")} / ${inherited}` : `${target.engine==="api" ? target.provider : target.runtime || target.provider} / ${targetModel === "" ? t("common.none") : targetModel}`;
      const meta = defaultSpecialist ? "" : [target.engine || (target.runtime ? "cli" : "api"), target.account, target.effort].filter(Boolean).join(" · ");
      return <View class="min-w-0 border-t border-border/60" accessibilityLabel={`${props.role}-target-${i+1}`}>
      <View class="min-w-0 flex-row flex-wrap items-center justify-between gap-3 px-5 py-3.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-3">
          <Text class="w-4 shrink-0 font-mono text-xs text-muted-foreground">{String(i+1)}</Text>
          <View class="min-w-0 flex-1 gap-0.5">
            <Tip tip={fullTip(label)} class="w-full min-w-0">
              <Text class="min-w-0 truncate text-sm font-medium text-foreground">{label}</Text>
            </Tip>
            {meta ? (
              <Tip tip={fullTip(meta)} class="w-full min-w-0">
                <Text class="min-w-0 truncate text-xs text-muted-foreground">{meta}</Text>
              </Tip>
            ) : null}
          </View>
        </View>
        <View class="ms-auto flex-row flex-wrap items-center justify-end gap-1">
          <Button accessibilityLabel={`${props.role} edit ${i+1}`} onPress={()=>edit.set(edit()===i ? null : i)} class={button}><Text class="text-xs text-primary">{t("providers.edit")}</Text></Button>
          <Button accessibilityLabel={`${props.role} up ${i+1}`} disabled={i===0} onPress={()=>{moveTarget(props.role,i,-1);edit.set(null);}} class={`${button} w-8 px-0`}><Text class="text-xs text-foreground">↑</Text></Button>
          <Button accessibilityLabel={`${props.role} down ${i+1}`} disabled={i===chain(props.role).length-1} onPress={()=>{moveTarget(props.role,i,1);edit.set(null);}} class={`${button} w-8 px-0`}><Text class="text-xs text-foreground">↓</Text></Button>
          <Button accessibilityLabel={`${props.role} remove ${i+1}`} onPress={()=>{removeTarget(props.role,i);edit.set(null);}} class={button}><Text class="text-xs text-foreground">{t("chain.remove")}</Text></Button>
        </View>
      </View>
      {edit()===i ? <TargetFields role={props.role} index={i} target={target} /> : null}
    </View>;})}
    <View class="items-start border-t border-border/60 px-5 py-3.5"><Button accessibilityLabel={`${props.role} add`} onPress={()=>addTarget(props.role)} class={button}><Text class="text-xs font-medium text-primary">{`+ ${t("motores.add")}`}</Text></Button></View>
  </SectionCard>;
}
export function Motores() {
  return (
    <View class="gap-5" accessibilityLabel="section-motores">
      <ChainEditor role="orchestrator" />
      <ChainEditor role="specialist" />
    </View>
  );
}

export function Specialist() {
  const advancedOpen = signal(false);
  return (
    <View class="gap-5" accessibilityLabel="section-specialist">
      <SegmentedTabs
        value={specialistTab()}
        onChange={(value) => specialistTab.set(value)}
        options={[
          { value: "preferences", label: t("setup.preferences") },
          { value: "chain", label: t("settings.chain") },
        ]}
      />
      {specialistTab() === "chain" ? (
        <ChainEditor role="specialist" />
      ) : (
        <View class="gap-5">
          <SectionCard title={t("builder.backend")} icon="bot">
            <SpecialistModelFields />
            <SettingSwitch field="specialistRotate" label={t("chain.rotate")} help={t("ux.hint.quotaRotate")} />
            <Row label={t("models.models")} help={t("motores.lede")}>
              <Button accessibilityLabel="open-motores" onPress={() => settingsSection.set("motores")} class={button}>
                <Text class="text-xs text-primary">{t("models.models")}</Text>
              </Button>
            </Row>
          </SectionCard>
          <RuntimeHealthPanel
            runtimes={(snapshot().workspaceChoices?.runtimes ?? []).map((r) => r.id)}
            title={t("runtime.checkLabel")}
          />
          <CollapsibleSection
            title={t("asset.advanced")}
            icon="boxes"
            triggerLabel="specialist-advanced-toggle"
            open={advancedOpen()}
            onOpenChange={(next) => advancedOpen.set(next)}
            contentClass="border-t border-border/60"
            badge={<Text class="font-mono text-xs text-muted-foreground">{`${settingStr("timeoutMinutes") || "—"}`}</Text>}
          >
            <View accessibilityLabel="specialist-advanced">
              <SettingNumber field="timeoutMinutes" label={t("settings.timeout")} help={t("ux.hint.timeoutMinutes")} range={[1, 240]} />
            </View>
          </CollapsibleSection>
        </View>
      )}
    </View>
  );
}
