import { Clipboard, computed, effect, Scroll, Text, View } from "nsh";
import { Button, Input, NumberInput, Progress, Select, Table, TableBody, TableCell, TableHead, TableHeader, TableRow, TextView } from "nsh/base";
import { isTurning, sendChat } from "../../chat";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { t } from "../../store";
import { SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { BAR_INDICATOR, BAR_TRACK } from "../../ui/data";
import {
  ensureQueries,
  formValues,
  linkFailureFor,
  openLink,
  queryState,
  setField,
} from "./openui-state";
import {
  openUIProgram,
  openUIQueries,
  openUIView,
  type OpenUIButtonNode,
  type OpenUIField,
  type OpenUIFieldNode,
  type OpenUIViewNode,
  type OpenUITone,
} from "./openui";
import { DISABLED, FOCUS, IconButton, round } from "../../ui/kit";

/*
  The native blocks an OpenUI program turns into. Every piece is the app's: the same cards, badges,
  callouts, tables, progress bars, fields and buttons the rest of the interface uses, with the
  theme's tokens. What nsh/base already draws (Table, Progress, Input, Select, Button, TextView) is
  used as it is; Stack, Card, KeyValue and Stat are composed from View and Text, as the legacy
  composes them from divs.

  A form's values belong to the message that drew it (`openui-state`), and a `Query` asks the shell
  for its data and draws the program's own defaults until the answer arrives.
*/

/** The legacy's tone fills, in the project's tokens. */
const TONE: Record<OpenUITone, string> = {
  neutral: "border-border bg-muted text-muted-foreground",
  info: "border-primary/30 bg-primary/10 text-primary",
  success: "border-success/30 bg-success/10 text-success",
  warning: "border-warning/30 bg-warning/10 text-warning",
  error: "border-destructive/30 bg-destructive/10 text-destructive",
};

const GAP = { sm: "gap-2", md: "gap-3", lg: "gap-5" } as const;

const TEXT_TONE = {
  default: "text-sm leading-relaxed text-foreground",
  muted: "text-sm leading-relaxed text-muted-foreground",
  strong: "text-sm leading-relaxed font-medium text-foreground",
} as const;

/** What every control in one message needs to read and keep its state. */
interface Env {
  taskId: string;
  messageId: string;
  stored: Record<string, unknown> | undefined;
}

/** A Markdown fence longer than any run of backticks in the code, so the block cannot close early. */
function fence(text: string): string {
  let longest = 0;
  let run = 0;
  for (const ch of text) {
    if (ch === "`") {
      run += 1;
      longest = Math.max(longest, run);
    } else {
      run = 0;
    }
  }
  return "`".repeat(Math.max(3, longest + 1));
}

const LANGUAGE = /^[A-Za-z0-9+#._-]*$/;

function CodeBlock(props: { text: string; language: string }) {
  const mark = fence(props.text);
  const language = LANGUAGE.test(props.language) ? props.language : "";
  return <TextView markdown={`${mark}${language}\n${props.text}\n${mark}`} selectable class="text-xs" />;
}

function TableBlock(props: { columns: string[]; rows: string[][] }) {
  return (
    <View class={`border border-border ${round("control")}`} accessibilityLabel="openui-table">
      <Table>
        <TableHeader>
          <TableRow class="flex-row gap-2 border-b border-border bg-muted/50 px-2 py-1.5">
            {props.columns.map((column) => (
              <TableHead class="min-w-0 flex-1">
                <Text class="text-xs font-medium text-foreground">{column}</Text>
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {props.rows.map((row, index) => (
            <TableRow class={`flex-row gap-2 px-2 py-1.5 ${index === props.rows.length - 1 ? "" : "border-b border-border/60"}`}>
              {props.columns.map((_, cell) => (
                <TableCell class="min-w-0 flex-1">
                  <Text class="text-xs text-foreground">{row[cell] ?? ""}</Text>
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </View>
  );
}

/** An unrenderable program as a bounded monospace block, never a wall of prose in the timeline. */
function FallbackProgram(props: { text: string }) {
  const program = openUIProgram(props.text);
  return (
    <View
      class={`min-w-0 w-full gap-1.5 border border-border bg-muted/40 px-3 py-2 ${round("card")}`}
      accessibilityLabel="openui-fallback"
    >
      <View class="flex-row items-center justify-end gap-2">
        <IconButton
          icon="Copy"
          label="copy-openui"
          hint={t("notes.copy")}
          size={GLYPH_SIZE.badge}
          onPress={() => {
            void Clipboard.writeText(program).catch(() => {});
          }}
        />
      </View>
      <Scroll bounces={false} class="max-h-64 min-h-0 w-full shrink-0 overflow-hidden" contentClass="min-w-0">
        <View selectable class="min-w-0 w-full">
          <Text class="min-w-0 w-full font-mono text-xs leading-relaxed text-foreground">{program}</Text>
        </View>
      </Scroll>
    </View>
  );
}

/** The words a field shows: what the person left, else the field's first value. */
function fieldValue(values: Record<string, string>, field: OpenUIField): string {
  return values[field.name] ?? field.initial;
}

function FieldView(props: { entry: OpenUIFieldNode; values: () => Record<string, string>; set: (field: OpenUIField, value: string) => void }) {
  const field: OpenUIField = props.entry.field;
  const chosen = (): string => fieldValue(props.values(), field);
  const numericValue = (): number | null => {
    const raw = chosen().trim();
    if (raw === "") return null;
    const number = Number(raw);
    return Number.isFinite(number) ? number : null;
  };
  const option = (): string => {
    if (field.kind !== "select") return "";
    return field.options.find((one) => one.value === chosen())?.label ?? "";
  };
  return (
    <View class="gap-1" accessibilityLabel={`openui-control ${field.name}`}>
      <Text class="text-xs text-muted-foreground">{props.entry.label}</Text>
      {field.kind === "input" ? (
        field.numeric ? (
          <NumberInput
            accessibilityLabel={`openui-field ${field.name}`}
            value={numericValue()}
            placeholder={field.placeholder}
            onChange={(event) => props.set(field, event.value === null ? "" : String(event.value))}
            class={`h-8 inline-flex flex-row items-center overflow-hidden border border-border/80 bg-input hover:border-ring/70 focus-within:border-ring ${round("control")}`}
            inputClass="min-w-0 flex-1 bg-transparent px-2 text-xs text-foreground"
            decrementButtonClass={`h-full w-6 shrink-0 items-center justify-center text-muted-foreground hover:bg-accent ${DISABLED}`}
            incrementButtonClass={`h-full w-6 shrink-0 items-center justify-center text-muted-foreground hover:bg-accent ${DISABLED}`}
            decrementButton={<Glyph name="Minus" size={GLYPH_SIZE.badge} tone="neutral" />}
            incrementButton={<Glyph name="Plus" size={GLYPH_SIZE.badge} tone="neutral" />}
          />
        ) : (
          <Input
            accessibilityLabel={`openui-field ${field.name}`}
            value={chosen()}
            placeholder={field.placeholder}
            onChange={(event) => props.set(field, event.value)}
            class={`h-8 border border-border/80 bg-input px-2 text-xs text-foreground hover:border-ring/70 focus:border-ring ${round("control")}`}
          />
        )
      ) : (
        <Select
          accessibilityLabel={`openui-field ${field.name}`}
          value={chosen() === "" ? null : chosen()}
          items={field.options.map((entry) => ({ value: entry.value, title: entry.label }))}
          onChange={(event) => {
            if (event.value !== null) props.set(field, event.value);
          }}
          popupClass={selectPopup()}
          itemClass={selectItem()}
          trigger={<SelectTrigger compact value={option()} placeholder={field.placeholder === "" ? "—" : field.placeholder} />}
        />
      )}
    </View>
  );
}

/**
 * The text a press sends to the model (legacy `toModelMessage`): the button's own words, then the
 * form's values when it has fields. The same words are the line the conversation shows.
 */
function clickText(button: OpenUIButtonNode, fields: OpenUIFieldNode[], values: Record<string, string>): string {
  if (button.action.kind !== "continue") return "";
  const lines = [`User clicked: ${button.action.message}`];
  if (fields.length > 0) {
    const form: Record<string, string> = {};
    for (const entry of fields) form[entry.field.name] = fieldValue(values, entry.field);
    lines.push(`Form values: ${JSON.stringify(form)}`);
  }
  return lines.join("\n");
}

function ButtonView(props: { button: OpenUIButtonNode; fields: OpenUIFieldNode[]; env: Env }) {
  const failure = (): string | null => (props.button.action.kind === "openUrl" ? linkFailureFor(props.button.action.url) : null);
  // A turn that is already running takes no second one, so the button says so instead of swallowing it.
  const blocked = (): boolean => props.button.action.kind === "continue" && isTurning(props.env.taskId);
  const press = (): void => {
    if (props.button.action.kind === "openUrl") {
      openLink(props.button.action.url);
      return;
    }
    const text = clickText(props.button, props.fields, formValues(props.env.taskId, props.env.messageId, props.env.stored));
    sendChat(props.env.taskId, text, props.button.action.message);
  };
  return (
    <View class="gap-1">
      <Button
        accessibilityLabel={`openui-button ${props.button.label}`}
        disabled={blocked()}
        onPress={press}
        class={
          props.button.variant === "primary"
            ? `bg-primary px-2.5 py-1.5 hover:bg-primary/90 ${FOCUS} ${DISABLED} ${round("control")}`
            : `border border-border bg-background px-2.5 py-1.5 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`
        }
      >
        <Text class={props.button.variant === "primary" ? "text-xs font-medium text-primary-foreground" : "text-xs font-medium text-foreground"}>
          {props.button.label}
        </Text>
      </Button>
      {failure() === null ? null : (
        <Text accessibilityLabel={`openui-link-error ${props.button.action.kind === "openUrl" ? props.button.action.url : ""}`} class="text-xs text-destructive">
          {failure() ?? ""}
        </Text>
      )}
    </View>
  );
}

function FormView(props: { node: Extract<OpenUIViewNode, { kind: "form" }>; env: Env }) {
  const values = () => formValues(props.env.taskId, props.env.messageId, props.env.stored);
  const set = (field: OpenUIField, value: string): void => setField(props.env.taskId, props.env.messageId, props.env.stored, field.name, value);
  return (
    <View class="gap-3" accessibilityLabel={`openui-form ${props.node.name}`}>
      <View class="gap-2">
        {props.node.fields.map((entry) => (
          <FieldView entry={entry} values={values} set={set} />
        ))}
      </View>
      <View class="flex-row flex-wrap gap-2">
        {props.node.buttons.map((button) => (
          <ButtonView button={button} fields={props.node.fields} env={props.env} />
        ))}
      </View>
    </View>
  );
}

function NodeView(props: { node: OpenUIViewNode; env: Env }) {
  const node = props.node;
  switch (node.kind) {
    case "stack":
      return (
        <View class={`${node.direction === "row" ? "flex-row flex-wrap items-start" : "flex-col"} ${GAP[node.gap]}`}>
          {node.children.map((child) => (
            <NodeView node={child} env={props.env} />
          ))}
        </View>
      );
    case "card":
      return (
        <View class={`gap-3 border border-border bg-card p-4 text-card-foreground ${round("card")}`}>
          <View>
            <Text class="text-sm font-semibold text-foreground">{node.title}</Text>
            {node.description === "" ? null : <Text class="mt-0.5 text-xs text-muted-foreground">{node.description}</Text>}
          </View>
          {node.children.map((child) => (
            <NodeView node={child} env={props.env} />
          ))}
        </View>
      );
    case "text":
      return <Text class={TEXT_TONE[node.tone]}>{node.text}</Text>;
    case "badge":
      return (
        <View class={`flex-row items-center self-start border px-1.5 py-0.5 ${round("chip")} ${TONE[node.tone]}`}>
          <Text class="text-xs font-medium">{node.label}</Text>
        </View>
      );
    case "callout":
      return (
        <View class={`border px-3 py-2.5 ${TONE[node.tone]} ${round("control")}`}>
          {node.title === "" ? null : <Text class="mb-0.5 text-sm font-semibold">{node.title}</Text>}
          <Text class="text-sm leading-relaxed">{node.text}</Text>
        </View>
      );
    case "stat":
      return (
        <View class={`border border-border bg-card px-3 py-2.5 ${round("control")}`}>
          <Text class="text-xs font-medium tracking-wide text-muted-foreground uppercase">{node.label}</Text>
          <Text class="mt-0.5 text-xl font-semibold tracking-tight text-foreground">{node.value}</Text>
          {node.delta === "" ? null : <Text class="text-xs text-muted-foreground">{node.delta}</Text>}
        </View>
      );
    case "progress": {
      const percent = Math.max(0, Math.min(100, (node.value / Math.max(1, node.max)) * 100));
      return (
        <View class="gap-1">
          <View class="flex-row items-baseline justify-between gap-2">
            <Text class="text-xs text-foreground">{node.label}</Text>
            <Text class="text-xs text-muted-foreground">{`${Math.round(percent)}%`}</Text>
          </View>
          <Progress value={percent} trackClass={BAR_TRACK} indicatorClass={BAR_INDICATOR} />
        </View>
      );
    }
    case "keyvalue":
      return (
        <View class="gap-1">
          {node.items.map((item) => (
            <View class="flex-row gap-3">
              <Text class="w-24 shrink-0 text-sm text-muted-foreground">{item.label}</Text>
              <Text class="min-w-0 flex-1 text-sm text-foreground">{item.value}</Text>
            </View>
          ))}
        </View>
      );
    case "table":
      return <TableBlock columns={node.columns} rows={node.rows} />;
    case "code":
      return <CodeBlock text={node.text} language={node.language} />;
    case "form":
      return <FormView node={node} env={props.env} />;
    default:
      return <View />;
  }
}

/**
 * One finished reply that is an OpenUI program. A parse error, an unknown component, a `Mutation`
 * or a view tool the shell could not answer falls back to the program's own Markdown, as the
 * legacy does; while a tool answer travels, the program's defaults are drawn and a quiet line says
 * it is still loading.
 */
export function OpenUIMessage(props: { text: string; taskId: string; messageId: string; context?: Record<string, unknown> }) {
  const env: Env = { taskId: props.taskId, messageId: props.messageId, stored: props.context };
  const plans = computed(() => openUIQueries(props.text));
  // After the first frame, and idempotent: a statement is asked once per message, however often
  // the row is redrawn.
  effect(() => {
    ensureQueries(props.taskId, props.messageId, plans());
  });
  const data = computed((): Record<string, unknown> => {
    const held: Record<string, unknown> = {};
    for (const plan of plans()) {
      const state = queryState(props.taskId, props.messageId, plan.name);
      if (state?.status === "ok") held[plan.name] = state.output;
    }
    return held;
  });
  const failed = computed(() => plans().some((plan) => queryState(props.taskId, props.messageId, plan.name)?.status === "error"));
  const pending = computed(() => plans().some((plan) => queryState(props.taskId, props.messageId, plan.name) === null));
  const node = computed((): OpenUIViewNode | null => (failed() ? null : openUIView(props.text, data())));
  return (
    <>
      {node() === null ? (
        <FallbackProgram text={props.text} />
      ) : (
        <View class="gap-2" accessibilityLabel="openui-message">
          <NodeView node={node() as OpenUIViewNode} env={env} />
          {pending() ? (
            <Text class="text-xs text-muted-foreground" accessibilityLabel="openui-loading">
              {t("tui.loading")}
            </Text>
          ) : null}
        </View>
      )}
    </>
  );
}
