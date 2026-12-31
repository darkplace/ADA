// The words of a reasoning effort and the one native `Select` the chat composer and Settings
// share. The levels are the real ones the snapshot (or a provider refresh) declares: nothing
// here invents a fallback list, and an empty list leaves the control hidden/disabled.
import { computed, Text, View, type JSX } from "nsh";
import { Select } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { t } from "../store";
import { DISABLED, FOCUS, round } from "./kit";
import { SelectTrigger, isSelectOpen, selectItem, selectPopup, setSelectOpen } from "./inputs";

const sameLevels = (a: readonly string[], b: readonly string[]): boolean =>
  a.length === b.length && a.every((value, index) => value === b[index]);

const sameItems = (
  a: readonly { value: string; title: string }[],
  b: readonly { value: string; title: string }[],
): boolean =>
  a.length === b.length && a.every((item, index) => item.value === b[index]?.value && item.title === b[index]?.title);

// Last non-empty levels seen by each effort picker, kept outside the component tree so a refresh
// that rebuilds the surrounding card never loses the options of an open menu.
const lastLevelsByKey = new Map<string, string[]>();

/**
 * The levels of an effort picker with a stable identity: a transient empty list from a concurrent
 * models/snapshot refresh keeps the last known levels while the picker is open, so the control
 * stays mounted and the open menu keeps its options.
 */
export function stableEffortLevels(
  label: string,
  provider: () => string | undefined,
  model: () => string | undefined,
  raw: () => readonly string[],
  includeDefault: boolean,
): () => string[] {
  const key = (): string => `${label}|${provider() ?? ""}|${model() ?? ""}|${includeDefault ? "all" : "raw"}`;
  const live = computed(() => effortLevels(raw(), includeDefault), { equals: sameLevels });
  return computed(
    () => {
      const next = live();
      const pairKey = key();
      if (next.length > 0) {
        lastLevelsByKey.set(pairKey, next);
        return next;
      }
      if (!isSelectOpen(label)) return next;
      return lastLevelsByKey.get(pairKey) ?? next;
    },
    { equals: sameLevels },
  );
}

/**
 * The visible label of an effort value: the provider's declared value, with its first letter
 * capitalized for readability. No per-model or fixed list of effort names exists here; the
 * `default` sentinel is the inherit option some pickers prepend, never a declared provider level.
 */
export function effortLabel(value: string): string {
  if (value === "default") return t("effort.default");
  return value === "" ? "" : value.charAt(0).toUpperCase() + value.slice(1);
}

/** The options of a select: the declared levels, optionally preceded by the `default` sentinel. */
export function effortLevels(raw: readonly string[], includeDefault: boolean): string[] {
  if (raw.length === 0) return [];
  const values = includeDefault ? ["default", ...raw] : [...raw];
  return [...new Set(values)];
}

/** The level the UI shows for a saved value: the value when it is real, else the default/first real one. */
export function resolveEffort(current: string, levels: readonly string[]): string {
  if (levels.length === 0) return "";
  if (levels.includes(current)) return current;
  return levels.includes("default") ? "default" : levels[0]!;
}

/** Props of the shared effort picker. */
export type EffortSelectProps = {
  /** Accessibility name of the native select (`effort-select`, `orchestrator-effort`, ...). */
  label: string;
  value: string;
  levels: readonly string[];
  onChange: (value: string) => void;
  disabled?: boolean;
  /** Settings that can inherit add the `default` sentinel to their real levels. */
  includeDefault?: boolean;
  /** Toolbar trigger (composer) or field trigger (Settings). */
  variant?: "field" | "ghost";
  placement?: "top" | "bottom";
  widthClass?: string;
  triggerClass?: string;
  /** Accessibility name of the current value text in the ghost trigger. */
  currentLabel?: string;
  /** Accessibility name of each option row; defaults to `effort-choice <value>`. */
  choiceLabel?: (value: string) => string;
  /** Accessibility label of the open options group, when a caller/test names the popup. */
  optionsLabel?: string;
  compact?: boolean;
};

/** A native `Select` (trigger without editable input) for effort levels. */
export function EffortSelect(props: EffortSelectProps) {
  // The open state lives outside the tree (keyed by the label), so a refresh that rebuilds the
  // surrounding card never closes the list or forgets which picker is open.
  const openKey = props.label;
  const open = (): boolean => isSelectOpen(openKey);
  const levels = computed(() => effortLevels(props.levels, props.includeDefault === true), { equals: sameLevels });
  const items = computed(
    () => levels().map((value) => ({ value, title: effortLabel(value) })),
    { equals: sameItems },
  );
  const current = (): string => resolveEffort(props.value, levels());
  const choiceLabel = (value: string): string =>
    props.choiceLabel ? props.choiceLabel(value) : `effort-choice ${value}`;
  const trigger = (): JSX.Element => {
    if (props.variant === "ghost") {
      return (
        <View
          class={`shrink-0 h-8 min-w-0 flex-row items-center gap-1.5 border border-transparent px-2.5 hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${round("control")} ${FOCUS} ${DISABLED}`}
        >
          <Glyph name="Gauge" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text
            class="shrink-0 text-xs text-foreground"
            accessibilityLabel={props.currentLabel}
          >
            {effortLabel(current())}
          </Text>
          <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
        </View>
      );
    }
    return (
      <SelectTrigger
        value={effortLabel(current())}
        placeholder={effortLabel(current())}
        disabled={props.disabled}
        compact={props.compact !== false}
        icon="Gauge"
        class={props.triggerClass ?? "w-full"}
      />
    );
  };
  return (
    <Select
      accessibilityLabel={props.label}
      items={items()}
      value={current() === "" ? null : current()}
      open={open()}
      onOpenChange={(event) => setSelectOpen(openKey, event.open)}
      disabled={props.disabled === true || levels().length === 0}
      placement={props.placement ?? "bottom"}
      align="start"
      offset={8}
      margin={8}
      cover={false}
      onChange={(event) => {
        if (event.value !== null) {
          setSelectOpen(openKey, false);
          props.onChange(event.value);
        }
      }}
      popupClass={`${props.widthClass ?? "w-56"} max-w-full ${selectPopup()}`}
      itemClass={selectItem()}
      listClass="max-h-64"
      renderItem={(entry) => {
        const active = (): boolean => current() === entry.value;
        const row = (
          <View class="w-full min-w-0 flex-row items-center gap-2" accessibilityLabel={choiceLabel(entry.value)}>
            <View class="w-4 shrink-0 items-center justify-center">
              {active() ? <Glyph name="Check" size={GLYPH_SIZE.badge} tone="primary" /> : null}
            </View>
            <Text class={`min-w-0 flex-1 text-xs ${active() ? "font-medium text-primary" : "text-popover-foreground"}`}>
              {effortLabel(entry.value)}
            </Text>
          </View>
        );
        if (props.optionsLabel !== undefined && entry.value === levels()[0]) {
          return (
            <View class="w-full min-w-0" accessibilityLabel={props.optionsLabel}>
              {row}
            </View>
          );
        }
        return row;
      }}
      trigger={trigger()}
    />
  );
}
