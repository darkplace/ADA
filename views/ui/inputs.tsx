// The fields of a form and of a page: the text field, the search field, the committed field, the
// chips, the switch, the segmented tabs, the slider and the number stepper over native `nsh/base`
// controls.
import { computed, signal, Text, type InputRef, type JSX, View } from "nsh";
import {
  Button,
  Input,
  NumberInput,
  Select,
  Slider,
  Switch as NativeSwitch,
  Tab,
  Tabs,
  Toggle,
  ToggleGroup,
} from "nsh/base";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../glyph";
import type { IconName } from "../icons";
import { animated, formError } from "../store";
import { DISABLED, FOCUS, InfoHint, round } from "./kit";
import { Row } from "./surfaces";

// ---- Text -------------------------------------------------------------------------------------

/**
 * A labelled text input of a form. `field` names it: its label turns destructive while the shell's
 * error names it.
 */
export function TextField(props: {
  field: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  multiline?: boolean;
  placeholder?: string;
  maxLength?: number;
  hint?: string;
  autoFocus?: boolean;
  disabled?: boolean;
  class?: string;
}) {
  // Signals are read inside the JSX, never at the top of a component: its body runs once.
  const failed = (): boolean => formError()?.field === props.field;
  return (
    <View class="min-w-0 max-w-full gap-1">
      <View class="min-w-0 flex-row items-start gap-1">
        <Text class={failed() ? "min-w-0 shrink text-xs text-destructive" : "min-w-0 shrink text-xs text-muted-foreground"}>{props.label}</Text>
        <InfoHint label={props.label} text={props.hint} class="mt-0.5" />
      </View>
      <Input
        accessibilityLabel={props.label}
        value={props.value}
        onChange={(e) => props.onChange(e.value)}
        autoFocus={props.autoFocus === true}
        disabled={props.disabled}
        multiline={props.multiline === true}
        maxLength={props.maxLength}
        placeholder={props.placeholder ?? ""}
        class={`${props.class ?? (props.multiline === true ? "min-h-20 py-2" : "h-9")} w-full border bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED} ${failed() ? "border-destructive" : "border-border/80"}`}
      />
    </View>
  );
}

/**
 * The search field of the legacy sidebar: a magnifier inside the field and its text in the 7th step,
 * at the height of a toolbar row.
 */
export function SearchField(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  /** The field's ref, for a caller that puts the caret in it (the collapsed sidebar's Search). */
  inputRef?: (node: InputRef) => void;
  class?: string;
}) {
  return (
    <View class={`relative min-w-0 flex-1 ${props.class ?? ""}`}>
      <View class="absolute inset-y-0 start-2 items-center justify-center" style={{ pointerEvents: "none" }}>
        <Glyph name="Search" size={GLYPH_SIZE.section} tone="neutral" />
      </View>
      <Input
        ref={props.inputRef}
        accessibilityLabel={props.label}
        value={props.value}
        disabled={props.disabled}
        onChange={(e) => props.onChange(e.value)}
        placeholder={props.placeholder ?? ""}
        class={`h-8 w-full border border-border/80 bg-input ps-7 pe-2 text-xs text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED}`}
      />
    </View>
  );
}

/** A text or number field that saves on Enter or when it loses focus, and says why a value is refused. */
export function CommitField(props: {
  label: string;
  value: string;
  disabled?: boolean;
  placeholder?: string;
  width?: string;
  /** Returns the readable reason a value is refused, or `null`. */
  validate?: (text: string) => string | null;
  /** Called with the text as it is typed, before it is committed: a Test button probes the draft on screen. */
  onDraft?: (text: string) => void;
  onCommit: (text: string) => void;
}) {
  const draft = signal<string | null>(null);
  const problem = signal<string | null>(null);
  const commit = () => {
    const text = (draft() ?? props.value).trim();
    const refused = props.validate?.(text) ?? null;
    problem.set(refused);
    if (refused !== null) return;
    draft.set(null);
    if (text !== props.value) props.onCommit(text);
  };
  return (
    <View class="min-w-0 max-w-full items-end gap-1">
      <Input
        accessibilityLabel={props.label}
        value={draft() ?? props.value}
        disabled={props.disabled === true}
        placeholder={props.placeholder ?? ""}
        onChange={(e) => {
          draft.set(e.value);
          props.onDraft?.(e.value);
        }}
        onSubmit={commit}
        onBlur={commit}
        class={`${props.width ?? "w-32"} max-w-full min-w-0 h-9 border bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED} ${problem() === null ? "border-border/80" : "border-destructive"}`}
      />
      {problem() === null ? null : (
        <Text class="min-w-0 max-w-full text-xs text-destructive" accessibilityLabel={`${props.label} problem`}>
          {problem() ?? ""}
        </Text>
      )}
    </View>
  );
}

// ---- Chips ------------------------------------------------------------------------------------

/** The shared skin of every chip: `Chip` (Button) and `ChipGroup` (ToggleGroup) draw the same shell. */
function chipSkin(active: boolean, small: boolean): string {
  return `${small ? "h-7 px-2" : "h-8 px-2.5"} min-h-0 inline-flex flex-row items-center justify-center border text-xs font-medium ${round("chip")} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${
    active
      ? "border-primary bg-primary/15 text-primary"
      : "border-border/80 bg-input/60 text-muted-foreground hover:bg-accent hover:text-foreground"
  }`;
}

/** The label of a chip, in its active or quiet tone. */
function chipText(active: boolean, small: boolean): string {
  return `${small || active ? "text-xs font-medium" : "text-xs"} ${active ? "text-primary" : "text-muted-foreground"}`;
}

/**
 * One value out of a list the domain supplies, as a chip: the form's and the Settings row's (`small`
 * for the toolbar of a panel, as the legacy log's filter), the pressed one filled.
 */
export function Chip(props: {
  label: string;
  active: boolean;
  onPress: () => void;
  /** What screen readers and tests call it when the visible label is not unique (`goal recomp`). */
  accessibilityLabel?: string;
  disabled?: boolean;
  /** The smaller chip of a panel toolbar (the legacy log filter). */
  small?: boolean;
  /** A chip that fits the row it is in: a label too long for it ends in an ellipsis, never cut. */
  truncate?: boolean;
}) {
  const small = (): boolean => props.small === true;
  return (
    <Button
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      disabled={props.disabled}
      selected={props.active}
      onPress={props.onPress}
      class={`${props.truncate === true ? "min-w-0 max-w-full shrink overflow-hidden " : ""}${chipSkin(props.active, small())}`}
    >
      <Text class={`${props.truncate === true ? "min-w-0 shrink truncate " : ""}${chipText(props.active, small())}`}>
        {props.label}
      </Text>
    </Button>
  );
}

/** One option of a list: its stored value and the word it shows. */
export interface Option {
  value: string;
  label: string;
  /** The section it belongs to, for a picker that groups its options. */
  group?: string;
}

/**
 * The choices of a model picker: each catalog it is given (provider catalog, detected/cached,
 * runtime CLI) followed by the saved value, each once and in order.
 */
export function modelOptions(
  catalogs: readonly (readonly (string | Option)[] | undefined)[],
  current?: string,
): Option[] {
  const options: Option[] = [];
  const seen = new Set<string>();
  const add = (entry: string | Option): void => {
    const option = typeof entry === "string" ? { value: entry, label: entry } : entry;
    if (option.value === "" || seen.has(option.value)) return;
    seen.add(option.value);
    options.push(option);
  };
  for (const catalog of catalogs) for (const entry of catalog ?? []) add(entry);
  if (current !== undefined && current !== "") add(current);
  return options;
}

/**
 * The chips of one value over native `ToggleGroup` + `Toggle` (`nsh/base`): keyboard arrow
 * navigation, uniform `h-8` height, and clean primary active state.
 */
export function ChipGroup(props: {
  value: string;
  options: readonly (string | Option)[];
  onChange: (value: string) => void;
  field?: string;
  /** The label above the chips (a form field); without it the chips are the control of a row. */
  label?: string;
  /** A first chip that clears the value (an optional field). */
  clearLabel?: string;
  disabled?: boolean;
  /** Chips start at the leading edge (a stacked row) instead of ending at the trailing one. */
  start?: boolean;
  /** The smaller chips of a panel toolbar. */
  small?: boolean;
}) {
  const option = (entry: string | Option): Option => (typeof entry === "string" ? { value: entry, label: entry } : entry);
  const chips = (): Option[] =>
    props.clearLabel === undefined ? props.options.map(option) : [{ value: "", label: props.clearLabel }, ...props.options.map(option)];
  const name = (entry: Option): string =>
    props.field === undefined ? entry.label : entry.value === "" && props.clearLabel !== undefined ? `${props.field} inherit` : `${props.field} ${entry.value}`;
  // A form's choice field starts at the leading edge; the control of a row ends at the trailing one.
  const aligned = (): string => (props.start === true || props.label !== undefined ? "flex-row flex-wrap gap-1" : "flex-row flex-wrap justify-end gap-1");
  return (
    <View class="min-w-0 max-w-full gap-1">
      {props.label === undefined ? null : <Text class="text-xs text-muted-foreground">{props.label}</Text>}
      <ToggleGroup axis="horizontal" disabled={props.disabled} class={aligned()}>
        {chips().map((entry) => {
          const active = (): boolean => props.value === entry.value;
          return (
            <Toggle
              accessibilityLabel={name(entry)}
              pressed={active()}
              disabled={props.disabled}
              onChange={() => props.onChange(entry.value)}
              class={chipSkin(active(), props.small === true)}
            >
              <Text class={chipText(active(), props.small === true)}>
                {entry.label}
              </Text>
            </Toggle>
          );
        })}
      </ToggleGroup>
    </View>
  );
}

/** Props for `SegmentedChoice`. */
export interface SegmentedChoiceProps {
  value: string;
  options: readonly (string | Option)[];
  onChange: (value: string) => void;
  field?: string;
  disabled?: boolean;
  small?: boolean;
}

/**
 * Joined segmented choice over native `ToggleGroup` + `Toggle` (`nsh/base`): a single recessed
 * frame holding mutually exclusive segments with keyboard arrow navigation.
 */
export function SegmentedChoice(props: SegmentedChoiceProps) {
  const option = (entry: string | Option): Option => (typeof entry === "string" ? { value: entry, label: entry } : entry);
  const entries = (): Option[] => props.options.map(option);
  const name = (entry: Option): string =>
    props.field !== undefined && props.field !== "" ? `${props.field} ${entry.value}` : entry.label;
  return (
    <ToggleGroup
      axis="horizontal"
      disabled={props.disabled}
      class={`inline-flex flex-row flex-wrap items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}
    >
      {entries().map((entry) => {
        const active = (): boolean => props.value === entry.value;
        return (
          <Toggle
            accessibilityLabel={name(entry)}
            pressed={active()}
            disabled={props.disabled}
            onChange={() => props.onChange(entry.value)}
            class={`${props.small === true ? "h-7 px-2" : "h-8 px-2.5"} min-h-0 shrink-0 inline-flex flex-row items-center justify-center whitespace-nowrap text-xs font-medium ${round("chip")} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${
              active()
                ? "bg-primary/15 text-primary hover:bg-primary/20"
                : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
            }`}
          >
            <Text class={`whitespace-nowrap text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>
              {entry.label}
            </Text>
          </Toggle>
        );
      })}
    </ToggleGroup>
  );
}

/** The shared trigger of every native `Select`: the field shell, its value and its chevron. */
export function SelectTrigger(props: {
  value?: string;
  placeholder?: string;
  disabled?: boolean;
  compact?: boolean;
  icon?: IconName;
  iconTone?: GlyphTone;
  textClass?: string;
  class?: string;
}) {
  const display = (): string => (props.value !== undefined && props.value !== "" ? props.value : (props.placeholder ?? ""));
  const muted = (): boolean => props.value === undefined || props.value === "";
  return (
    <View
      class={`${props.class ?? "w-full"} min-w-0 flex-row items-center justify-between gap-2 border border-border/80 bg-input px-2.5 ${props.disabled === true ? "opacity-50" : "hover:border-ring/70 hover:bg-accent"} ${props.compact === true ? "h-8" : "h-9"} ${round("control")}`}
    >
      {props.icon === undefined ? null : <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone={props.iconTone ?? "neutral"} />}
      <Text class={`line-clamp-1 min-w-0 flex-1 ${props.textClass ?? (props.compact === true ? "text-xs" : "text-sm")} ${muted() ? "text-muted-foreground" : "text-foreground"}`}>
        {display()}
      </Text>
      <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
    </View>
  );
}

/** The popup and row skin every app select shares. */
export const selectPopup = (): string => `max-h-64 border border-border/80 bg-popover p-1 shadow-md ${round("card")} ${animated() ? "transition-opacity duration-150" : ""}`;
export const selectItem = (): string => `flex-row items-center px-2 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-accent ${round("control")}`;

/**
 * Open state of the app's searchable pickers, kept outside the component tree so a snapshot
 * refresh or a remount of the surrounding card never closes the open list. Only one list is open
 * at a time; a choice, outside press, Escape or Tab closes it.
 */
export const selectOpenKey = signal<string | null>(null);

export function isSelectOpen(key: string): boolean {
  return key !== "" && selectOpenKey() === key;
}

export function setSelectOpen(key: string, open: boolean): void {
  if (open) {
    selectOpenKey.set(key);
  } else if (selectOpenKey() === key) {
    selectOpenKey.set(null);
  }
}

/**
 * Searchable single-select over native `nsh/base` `Select` (`searchable`, `renderItem`,
 * `renderGroup`) with the shared trigger and the open state kept across snapshot refreshes.
 */
export function SearchableSelect(props: {
  label: string;
  value: string;
  options: readonly Option[];
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  class?: string;
  compact?: boolean;
  /** Stable key for the open state when several pickers share a label. */
  openKey?: string;
  /** What the list shows while it has no items, instead of a blank popup. */
  empty?: JSX.Element;
  /** Ran when the list opens (the caller refreshes the active provider's models/efforts). */
  onOpen?: () => void;
}) {
  const openKey = props.openKey ?? props.label;
  const items = computed(
    () => props.options.map((option) => ({ value: option.value, title: option.label, ...(option.group !== undefined ? { group: option.group } : {}) })),
    { equals: (a, b) => a.length === b.length && a.every((item, index) => item.value === b[index]?.value && item.title === b[index]?.title && item.group === b[index]?.group) },
  );
  const shown = (): string => props.options.find((option) => option.value === props.value)?.label ?? props.value;
  return (
    <Select
      accessibilityLabel={props.label}
      items={items()}
      value={props.value === "" ? null : props.value}
      open={isSelectOpen(openKey)}
      onOpenChange={(event) => {
        setSelectOpen(openKey, event.open);
        if (event.open) props.onOpen?.();
      }}
      searchable
      searchAccessibilityLabel={props.label}
      placeholder={props.placeholder ?? shown()}
      empty={props.empty}
      disabled={props.disabled}
      placement="bottom"
      align="start"
      offset={4}
      margin={8}
      cover={false}
      onChange={(event) => {
        if (event.value !== null) {
          setSelectOpen(openKey, false);
          props.onChange(event.value);
        }
      }}
      popupClass={selectPopup()}
      popupStartingClass={animated() ? "opacity-0" : undefined}
      popupEndingClass={animated() ? "opacity-0" : undefined}
      searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`}
      itemClass={selectItem()}
      groupClass="px-2.5 pt-2 pb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground"
      renderItem={(entry) => (
        <View accessibilityLabel={`${props.label} ${entry.value}`} class="min-w-0 flex-1 flex-row items-center gap-2">
          <Text class="truncate text-xs text-popover-foreground">{entry.title}</Text>
        </View>
      )}
      renderGroup={(group) => (
        <Text class="min-w-0 px-2.5 pt-2 pb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{group.title}</Text>
      )}
      trigger={
        <SelectTrigger
          value={shown()}
          placeholder={props.placeholder ?? shown()}
          disabled={props.disabled}
          compact={props.compact}
          class={props.class}
        />
      }
    />
  );
}

// ---- Slider and Number Stepper ----------------------------------------------------------------

/** Props for `SliderField`. */
export interface SliderFieldProps {
  label?: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  hint?: string;
  accessibilityLabel?: string;
  formatValue?: (value: number) => string;
  onChange: (value: number) => void;
  onChangeEnd?: (value: number) => void;
  class?: string;
  widthClass?: string;
  /** Inline places the readout beside the slider without a top label row. */
  inline?: boolean;
}

/**
 * Reusable numeric slider over native `nsh/base` `Slider` with optimistic drag readout in
 * tabular monospace numerals and optional label + `InfoHint`.
 */
export function SliderField(props: SliderFieldProps) {
  const draft = signal<number | null>(null);
  const shown = (): number => draft() ?? props.value;
  const apply = (next: number | null, clearDraft: boolean, ended: boolean): void => {
    draft.set(clearDraft ? null : next);
    if (next !== null && next !== props.value) {
      props.onChange(next);
    }
    if (ended && next !== null) {
      props.onChangeEnd?.(next);
    }
  };
  const readout = (): string => (props.formatValue ? props.formatValue(shown()) : String(shown()));
  const slider = (
    <View class={`${props.widthClass ?? "w-full"} min-w-0 max-w-full flex-row items-center gap-2.5 ${props.class ?? ""}`}>
      <View class="min-w-0 flex-1">
        <Slider
          accessibilityLabel={props.accessibilityLabel ?? props.label}
          min={props.min}
          max={props.max}
          step={props.step ?? 1}
          value={shown()}
          disabled={props.disabled}
          onChange={(e) => apply(typeof e.value === "number" ? e.value : null, false, false)}
          onChangeEnd={(e) => apply(typeof e.value === "number" ? e.value : null, true, true)}
          trackClass={`h-6 justify-center ${DISABLED}`}
          indicatorClass="h-1.5 rounded-full bg-muted"
          rangeClass="rounded-full bg-primary"
          thumbClass={`size-4 rounded-full border border-primary/40 bg-primary shadow-sm hover:bg-primary/90 focus-visible:ring-2 focus-visible:ring-ring/40 ${DISABLED}`}
        />
      </View>
      <Text class="min-w-10 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">
        {readout()}
      </Text>
    </View>
  );
  if (props.label === undefined || props.inline === true) return slider;
  return (
    <View class="min-w-0 max-w-full gap-1">
      <View class="min-w-0 flex-row items-start gap-1">
        <Text class="min-w-0 shrink text-xs text-muted-foreground">{props.label}</Text>
        <InfoHint label={props.label} text={props.hint} class="mt-0.5" />
      </View>
      {slider}
    </View>
  );
}

/** Props for `NumberStepField`. */
export interface NumberStepFieldProps {
  label?: string;
  value: number | null;
  onChange: (value: number | null) => void;
  onSubmit?: (value: number | null) => void;
  onBlur?: () => void;
  min?: number;
  max?: number;
  step?: number;
  disabled?: boolean;
  readonly?: boolean;
  placeholder?: string;
  hint?: string;
  error?: string | null;
  accessibilityLabel?: string;
  prefix?: JSX.Element;
  suffix?: JSX.Element;
  class?: string;
  widthClass?: string;
}

/**
 * Reusable numeric stepper over native `nsh/base` `NumberInput` with horizontal `flex-row`
 * layout and inline `−` / `+` step buttons.
 */
export function NumberStepField(props: NumberStepFieldProps) {
  const hasError = (): boolean => props.error !== undefined && props.error !== null && props.error !== "";
  const stepBtnClass = () =>
    `inline-flex h-full w-8 shrink-0 items-center justify-center text-muted-foreground hover:bg-accent hover:text-foreground active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${DISABLED}`;
  const input = (
    <View class="min-w-0 max-w-full gap-1">
      <NumberInput
        accessibilityLabel={props.accessibilityLabel ?? props.label}
        min={props.min}
        max={props.max}
        step={props.step ?? 1}
        value={props.value}
        disabled={props.disabled}
        readonly={props.readonly}
        placeholder={props.placeholder}
        onChange={(e) => props.onChange(e.value)}
        onSubmit={props.onSubmit ? (e) => props.onSubmit!(e.value) : undefined}
        onBlur={props.onBlur}
        prefix={props.prefix}
        suffix={props.suffix}
        class={`inline-flex flex-row items-center overflow-hidden h-9 ${props.widthClass ?? "w-36"} min-w-0 max-w-full border bg-input hover:border-ring/70 focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/30 ${DISABLED} ${round("control")} ${hasError() ? "border-destructive" : "border-border/80"} ${props.class ?? ""}`}
        inputClass="min-w-0 flex-1 bg-transparent px-2 text-center font-mono text-sm tabular-nums text-foreground"
        decrementButtonClass={`${stepBtnClass()} border-r border-border/60`}
        incrementButtonClass={`${stepBtnClass()} border-l border-border/60`}
        decrementButton={<Glyph name="Minus" size={GLYPH_SIZE.badge} tone="neutral" />}
        incrementButton={<Glyph name="Plus" size={GLYPH_SIZE.badge} tone="neutral" />}
      />
      {hasError() ? (
        <Text class="min-w-0 max-w-full text-xs text-destructive" accessibilityLabel={`${props.accessibilityLabel ?? props.label ?? "number"} problem`}>
          {props.error ?? ""}
        </Text>
      ) : null}
    </View>
  );
  if (props.label === undefined) return input;
  return (
    <View class="min-w-0 max-w-full gap-1">
      <View class="min-w-0 flex-row items-start gap-1">
        <Text class={hasError() ? "min-w-0 shrink text-xs text-destructive" : "min-w-0 shrink text-xs text-muted-foreground"}>{props.label}</Text>
        <InfoHint label={props.label} text={props.hint} class="mt-0.5" />
      </View>
      {input}
    </View>
  );
}

// ---- Switch -----------------------------------------------------------------------------------

/**
 * The one switch of the app. The legacy's skin (a muted track, a thumb of the foreground colour,
 * the primary track when on) over the native `Switch`, which owns the presses, the keyboard and what
 * screen readers hear. A `label` is its visible word and also its accessible name, inside the switch
 * so that pressing the word toggles it as the legacy's `label` does; `class` styles the row that holds
 * the word and the track, which a caller reverses to draw the word before the track.
 */
export function Switch(props: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  /** The visible word inside the switch, which is also its accessible name. */
  label?: string;
  /** The word's classes (its colour, its room in the row). */
  labelClass?: string;
  /** The accessible name when there is no visible word (`SwitchRow` shows it in the card's column). */
  accessibilityLabel?: string;
  /** The switch's own classes: the row that holds the word and the track. */
  class?: string;
}) {
  // The track is a row, as the legacy's `inline-flex` switch: the thumb starts at the padding and
  // `translate-x-4` lands it inside the track. A view is a column by default here, which centred the
  // thumb, so the checked one stuck out on the right.
  return (
    <NativeSwitch
      class={`group ${props.class ?? ""}`}
      // The word is the switch's own text, so it already names it for screen readers; the label
      // attribute is for the switches whose name lives in the card's label column.
      accessibilityLabel={props.label === undefined ? props.accessibilityLabel : undefined}
      checked={props.checked}
      disabled={props.disabled === true}
      onChange={(e) => props.onChange(e.checked)}
      trackClass={`h-5 w-9 shrink-0 flex-row items-center rounded-full border border-transparent bg-muted-foreground/25 p-0.5 hover:bg-muted-foreground/35 checked:border-primary checked:bg-primary checked:hover:bg-primary group-focus-visible:ring-2 group-focus-visible:ring-ring/30 ${animated() ? "transition-colors" : ""} ${DISABLED}`}
      thumbClass={`size-4 rounded-full bg-foreground checked:bg-primary-foreground checked:translate-x-4 ${animated() ? "transition-transform" : ""}`}
    >
      {props.label === undefined ? undefined : <Text class={props.labelClass ?? "flex-1 text-sm text-foreground"}>{props.label}</Text>}
    </NativeSwitch>
  );
}

/**
 * A switch of a form, in the legacy's order: its word at the start and the control at the end. The
 * word is the switch's child (its accessible name and a press area of its own), and the row is
 * reversed so it is drawn before the track. `field` names it, and the word turns destructive while
 * the shell's error names it.
 */
export function SwitchField(props: {
  field?: string;
  label: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  // Read inside the JSX: the word follows the shell's error.
  const failed = (): boolean => props.field !== undefined && formError()?.field === props.field;
  return (
    <Switch
      class="w-full min-w-0 flex-row-reverse items-center gap-2"
      label={props.label}
      labelClass={failed() ? "min-w-0 flex-1 text-sm text-destructive" : "min-w-0 flex-1 text-sm text-foreground"}
      checked={props.checked}
      disabled={props.disabled}
      onChange={props.onChange}
    />
  );
}

/** A switch row: its label in the card's label column and the switch as the control. */
export function SwitchRow(props: { label: string; help?: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void }) {
  return (
    <Row label={props.label} help={props.help} inline>
      <Switch accessibilityLabel={props.label} checked={props.checked} disabled={props.disabled} onChange={props.onChange} />
    </Row>
  );
}

// ---- Groups -----------------------------------------------------------------------------------

/** The inspector's read-only block: what this milestone does not let the form change. */
export function ReadOnlyBlock(props: { children?: JSX.Element }) {
  return <View class={`gap-1 border border-border p-3 ${round("control")}`}>{props.children}</View>;
}

/**
 * The tabs inside a page (Chat, Usage, About): the native `Tabs` and `Tab` in the legacy's segmented
 * box, one `Tab` per option, the open one filled. It replaces the hand-made pills of the pages. As
 * the legacy's `TabsList` (`h-auto w-full flex-wrap justify-start`), each tab keeps its label's width
 * and a list too wide for the pane wraps onto a second row instead of breaking a word in two.
 */
export function SegmentedTabs(props: {
  value: string;
  options: readonly Option[];
  onChange: (value: string) => void;
  accessibilityLabel?: string;
}) {
  return (
    <View accessibilityLabel="subtabs">
      <Tabs
        orientation="horizontal"
        accessibilityLabel={props.accessibilityLabel}
        class={`inline-flex flex-row flex-wrap items-center bg-muted p-0.5 ${round("control")}`}
      >
        {props.options.map((option) => (
          <Tab
            accessibilityLabel={`tab ${option.value}`}
            selected={props.value === option.value}
            onPress={() => props.onChange(option.value)}
            class={`h-8 min-h-0 shrink-0 inline-flex flex-row items-center justify-center whitespace-nowrap px-2.5 text-xs font-medium hover:bg-accent selected:bg-background ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("chip")}`}
          >
            <Text
              class={`whitespace-nowrap text-xs font-medium ${props.value === option.value ? "text-foreground" : "text-muted-foreground"}`}
            >
              {option.label}
            </Text>
          </Tab>
        ))}
      </Tabs>
    </View>
  );
}
