import { Image, Scroll, Text, View } from "nsh";
import { Input, Progress, Select } from "nsh/base";
import {
  canRender, cancelRender, pickHtml, renderBusy, renderState, startRender, updateRender,
} from "../../render";
import { selectedProject, t } from "../../store";
import { BAR_INDICATOR, BAR_TRACK } from "../../ui/data";
import { NumberStepField, SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, round } from "../../ui/kit";
import { Badge, EmptyState } from "../../ui/surfaces";
import { NoContext } from "./parts";

const FORMATS = [{ value: "png", title: "PNG" }, { value: "webm", title: "WebM" }];

function OutputNumber(props: {
  label: string;
  value: number | null;
  disabled: boolean;
  onChange: (value: number | null) => void;
}) {
  return (
    <View class="min-w-0 flex-1">
      <NumberStepField
        label={props.label}
        accessibilityLabel={props.label}
        value={props.value}
        min={1}
        max={0xffffffff}
        step={1}
        widthClass="w-full"
        disabled={props.disabled}
        onChange={props.onChange}
      />
    </View>
  );
}

export function Render() {
  const projectId = () => selectedProject()?.id ?? "";
  const state = () => renderState(projectId());
  const busy = () => renderBusy(state());
  const field = () => `h-9 w-full border border-border/80 bg-input px-2.5 hover:border-ring/70 ${FOCUS} ${DISABLED} ${round("control")}`;

  return (
    <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="p-3" accessibilityLabel="panel-body-render">
      {selectedProject() === null ? (
        <NoContext icon="MonitorPlay" text={t("work.noRoot")} />
      ) : !selectedProject()?.folder.trim() ? (
        <EmptyState icon="MonitorPlay" text={t("work.noRoot")} />
      ) : (
        <View class="gap-3">
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">{t("main.target.file")}</Text>
            <View class="flex-row items-center gap-2">
              <View class="min-w-0 flex-1">
                <Input
                  accessibilityLabel={t("main.target.file")}
                  class={`${field()} font-mono text-sm text-foreground`}
                  value={state().html}
                  disabled={busy() || state().picking}
                  onChange={(event) => updateRender(projectId(), { html: event.value })}
                />
              </View>
              <ActionButton
                label={t("integrations.local.chooseFile")}
                disabled={busy() || state().picking}
                onPress={() => pickHtml(projectId(), t("integrations.local.chooseFile"))}
              />
            </View>
          </View>
          <View class="min-w-0 flex-row flex-wrap gap-2">
            <OutputNumber
              label={t("render.fps")}
              value={state().fps}
              disabled={busy()}
              onChange={(fps) => updateRender(projectId(), { fps })}
            />
            <OutputNumber
              label={t("render.frames")}
              value={state().frames}
              disabled={busy()}
              onChange={(frames) => updateRender(projectId(), { frames })}
            />
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">{t("render.format")}</Text>
            <Select
              accessibilityLabel={t("render.format")}
              items={FORMATS}
              value={state().format}
              disabled={busy()}
              onChange={({ value }) => {
                if (value === "png" || value === "webm") updateRender(projectId(), { format: value });
              }}
              popupClass={selectPopup()}
              itemClass={selectItem()}
              trigger={<SelectTrigger value={FORMATS.find((item) => item.value === state().format)?.title ?? state().format} disabled={busy()} />}
            />
          </View>
          <ActionToolbar class="flex-row flex-wrap items-center gap-2">
            <ActionToolbarGroup class="flex-row items-center gap-2">
              <ActionButton label={t("common.start")} primary disabled={!canRender(state())} onPress={() => startRender(projectId())} />
              <ActionButton label={t("common.cancel")} disabled={state().phase !== "running"} onPress={() => cancelRender(projectId())} />
            </ActionToolbarGroup>
          </ActionToolbar>
          {state().total > 0 ? (
            <View class="gap-1">
              <Text class="font-mono text-xs text-muted-foreground">{state().frame}/{state().total}</Text>
              <Progress
                value={(100 * state().frame) / state().total}
                indeterminate={busy() && state().frame === state().total}
                accessibilityLabel={t("render.title")}
                trackClass={BAR_TRACK}
                indicatorClass={busy() && state().frame === state().total ? `${BAR_INDICATOR} w-1/3` : BAR_INDICATOR}
              />
            </View>
          ) : null}
          {state().phase === "cancelled" ? <Badge tone="neutral" text={t("state.cancelled")} /> : null}
          {state().phase === "error" ? <Badge tone="bad" text={t("tui.section.error")} /> : null}
          {state().preview !== null ? (
            <Image
              accessibilityLabel={t("settings.preview")}
              src={state().preview ?? ""}
              class={`h-40 w-full bg-muted/30 ${round("card")}`}
              style={{ objectFit: "contain" }}
            />
          ) : null}
          {state().path !== null ? (
            <Text class="font-mono text-xs text-muted-foreground">{state().path}</Text>
          ) : null}
        </View>
      )}
    </Scroll>
  );
}
