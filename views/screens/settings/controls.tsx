// Settings controls bound to the settings document: each one reads its field through the store and
// saves through `saveSettings` (one `ada.settings.save` post). None of them knows about SQL or JSON.
import { signal, Text, View } from "nsh";
import { Select } from "nsh/base";
import { saveSettings, settingBool, settingNum, settingStr, snapshot, t } from "../../store";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { type Option, ChipGroup, CommitField, NumberStepField, SearchableSelect, SelectTrigger, SliderField, SwitchRow } from "../../ui/inputs";
import { fmt, round } from "../../ui/kit";
import { Row } from "../../ui/surfaces";

/** The list of a settings picker: the legacy popover, one row per value. */
export const PICKER_POPUP = (): string => `max-h-64 border border-border bg-popover p-1 shadow-md ${round("card")}`;
export const PICKER_ITEM = (): string => `flex-row items-center px-2 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-accent ${round("control")}`;

export function SettingSwitch(props: { field: string; label: string; help?: string; disabled?: boolean }) {
  return (
    <SwitchRow
      label={props.label}
      help={props.help}
      checked={settingBool(props.field)}
      disabled={props.disabled}
      onChange={(checked) => saveSettings({ [props.field]: checked })}
    />
  );
}

/** A choice of fixed values, as chips. `numeric` fields hold numbers (the chips' values are their text). */
export function SettingChoice(props: {
  field: string;
  label: string;
  help?: string;
  options: readonly Option[];
  numeric?: boolean;
  disabled?: boolean;
  /** Many options: the label above, the chips wrapping beneath it. */
  stacked?: boolean;
}) {
  return (
    <Row label={props.label} help={props.help} stacked={props.stacked}>
      <ChipGroup
        start={props.stacked}
        field={props.field}
        value={props.numeric === true ? String(settingNum(props.field)) : settingStr(props.field)}
        options={props.options}
        disabled={props.disabled}
        onChange={(value) => saveSettings({ [props.field]: props.numeric === true ? Number(value) : value })}
      />
    </Row>
  );
}

/**
 * The picker itself, without its row: the legacy `SettingsSelect` (a native combobox, not chips).
 * The trigger shows the chosen label; the list opens over it. `numeric` fields hold numbers.
 */
export function SettingPicker(props: {
  field: string;
  label: string;
  options: readonly Option[];
  numeric?: boolean;
  disabled?: boolean;
  /** Fills its box instead of the settings column's own width. */
  wide?: boolean;
  /** Force searchable combobox (`true`, even with 8 or fewer options) or the native select list (`false`, even with more than 8). */
  searchable?: boolean;
}) {
  const items = (): { value: string; title: string }[] => props.options.map((option) => ({ value: option.value, title: option.label }));
  const chosen = (): string => (props.numeric === true ? String(settingNum(props.field)) : settingStr(props.field));
  const shown = (): string => items().find((item) => item.value === chosen())?.title ?? chosen();
  const useSearch = (): boolean => props.searchable === true || (props.searchable !== false && props.options.length > 8);
  return (
    <View class={`${props.wide === true ? "w-full" : "w-64"} max-w-full min-w-0`}>
      {useSearch() ? (
        <SearchableSelect
          label={props.label}
          value={chosen()}
          options={props.options}
          disabled={props.disabled}
          onChange={(next) => saveSettings({ [props.field]: props.numeric === true ? Number(next) : next })}
        />
      ) : (
        <Select
          accessibilityLabel={props.label}
          value={chosen()}
          items={items()}
          disabled={props.disabled}
          placement="bottom"
          align="start"
          offset={4}
          margin={8}
          cover={false}
          onChange={(event) => {
            if (event.value === null) return;
            saveSettings({ [props.field]: props.numeric === true ? Number(event.value) : event.value });
          }}
          popupClass={PICKER_POPUP()}
          itemClass={PICKER_ITEM()}
          trigger={<SelectTrigger value={shown()} disabled={props.disabled} />}
        />
      )}
    </View>
  );
}

/** A labelled row whose control is the picker: the whole field of a Settings card. */
export function SettingSelect(props: {
  field: string;
  label: string;
  help?: string;
  options: readonly Option[];
  numeric?: boolean;
  disabled?: boolean;
  /** The label above the control (a picker that is not the only one in its row). */
  stacked?: boolean;
  /** Force searchable combobox (`true`) or the native select list (`false`). */
  searchable?: boolean;
}) {
  return (
    <Row label={props.label} help={props.help} stacked={props.stacked}>
      <SettingPicker field={props.field} label={props.label} options={props.options} numeric={props.numeric} disabled={props.disabled} searchable={props.searchable} />
    </Row>
  );
}

/** Props for `InlineSlider`. */
export interface InlineSliderProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  accessibilityLabel: string;
  formatValue?: (v: number) => string;
  onChange: (value: number) => void;
  widthClass?: string;
}

/**
 * Compact native `Slider` paired with a tabular numeric readout over `SliderField`.
 */
export function InlineSlider(props: InlineSliderProps) {
  return (
    <SliderField
      inline
      accessibilityLabel={props.accessibilityLabel}
      value={props.value}
      min={props.min}
      max={props.max}
      step={props.step}
      disabled={props.disabled}
      formatValue={props.formatValue}
      widthClass={props.widthClass ?? "w-64"}
      onChange={props.onChange}
    />
  );
}

/** A labelled settings row wrapping `InlineSlider`, bound to a numeric settings field. */
export function SettingSlider(props: {
  field: string;
  label: string;
  help?: string;
  min?: number;
  max?: number;
  step?: number;
  disabled?: boolean;
  accessibilityLabel?: string;
  formatValue?: (v: number) => string;
}) {
  const range = (): [number, number] => snapshot().settingsChoices.ranges[props.field] ?? [0, 100];
  return (
    <Row label={props.label} help={props.help}>
      <InlineSlider
        accessibilityLabel={props.accessibilityLabel ?? props.field}
        value={settingNum(props.field)}
        min={props.min ?? range()[0]}
        max={props.max ?? range()[1]}
        step={props.step}
        disabled={props.disabled}
        formatValue={props.formatValue}
        widthClass="w-64"
        onChange={(val) => saveSettings({ [props.field]: val })}
      />
    </Row>
  );
}

/** A whole number inside the range the shell lists for the field (`settingsChoices.ranges`), using horizontal `NumberStepField`. */
export function SettingNumber(props: { field: string; label: string; help?: string; disabled?: boolean; range?: [number, number] }) {
  const range = (): [number, number] => props.range ?? snapshot().settingsChoices.ranges[props.field] ?? [0, 1000000];
  const draft = signal<number | null | undefined>(undefined);
  const problem = signal<string | null>(null);
  const clampedFromInvalid = signal(false);
  const validate = (val: number | null): string | null => {
    const [min, max] = range();
    return val !== null && Number.isInteger(val) && val >= min && val <= max ? null : fmt(t("chat.enterNumber"), { min, max });
  };
  const commit = (val: number | null) => {
    const [min, max] = range();
    if (clampedFromInvalid()) {
      problem.set(fmt(t("chat.enterNumber"), { min, max }));
      return;
    }
    const refused = validate(val);
    problem.set(refused);
    if (refused !== null || val === null) return;
    draft.set(undefined);
    if (val !== settingNum(props.field)) saveSettings({ [props.field]: val });
  };
  return (
    <Row label={props.label} help={props.help}>
      <NumberStepField
        accessibilityLabel={props.label}
        min={range()[0]}
        max={range()[1]}
        step={1}
        widthClass="w-40"
        value={draft() !== undefined ? draft()! : settingNum(props.field)}
        disabled={props.disabled}
        error={problem()}
        onChange={(next) => {
          const [min, max] = range();
          const prev = draft();
          const current = settingNum(props.field);
          if (next === null) {
            clampedFromInvalid.set(false);
            draft.set(null);
            problem.set(null);
            return;
          }
          if (!Number.isInteger(next) || next < min || next > max) {
            clampedFromInvalid.set(false);
            draft.set(next);
            problem.set(fmt(t("chat.enterNumber"), { min, max }));
            return;
          }
          if (
            (prev !== undefined && prev !== null && ((prev > max && next === max) || (prev < min && next === min))) ||
            (clampedFromInvalid() && next === prev)
          ) {
            clampedFromInvalid.set(true);
            draft.set(next);
            problem.set(fmt(t("chat.enterNumber"), { min, max }));
            return;
          }
          clampedFromInvalid.set(false);
          problem.set(null);
          if (prev === undefined && Math.abs(next - current) === 1 && next !== current) {
            draft.set(undefined);
            saveSettings({ [props.field]: next });
            return;
          }
          draft.set(next);
        }}
        onSubmit={(val) => commit(val)}
        onBlur={() => commit(draft() !== undefined ? draft()! : settingNum(props.field))}
      />
    </Row>
  );
}

/** A USD amount of 0 or more. `value` and `onSave` let a nested field (a provider cap) reuse it. */
export function MoneyRow(props: { label: string; help?: string; value: number; onSave: (value: number) => void }) {
  return (
    <Row label={props.label} help={props.help}>
      <CommitField
        label={props.label}
        value={String(props.value)}
        validate={(text) => (/^\d+(\.\d{1,4})?$/.test(text) && Number(text) <= 1e9 ? null : t("chat.enterNumber"))}
        onCommit={(text) => props.onSave(Number(text))}
      />
    </Row>
  );
}

/** The label of a Jev provider id: the products keep their names, `auto` is translated. */
export const jevLabel = (id: string): string =>
  id === "auto" ? t("usage.quotaAuto") : id === "commandcode" ? "Command Code" : id === "freellmapi" ? "FreeLLMAPI" : id === "openrouter" ? "OpenRouter" : id;
