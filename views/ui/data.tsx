// The data surfaces: bars over `Progress` and `Plot`/`Bar`, tables over `Table` and `DataTable`,
// and the progress ring over `Plot`/`Arc` from `nsh/base` and `nsh/base/plot`.
import { Text, token, View, type JSX } from "nsh";
import { Progress, Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "nsh/base";
import { Arc, Bar, Plot, PlotAxis, PlotLabel } from "nsh/base/plot";

export {
  DataTable as NativeDataTable,
  type DataTableAlign,
  type DataTableCell,
  type DataTableClasses,
  type DataTableColumn,
  type DataTableHeaderCell,
  type DataTablePress,
  type DataTableProps,
  type DataTableRef,
  type DataTableSelection,
  type DataTableSort,
  type DataTableSortDirection,
  type DataTableStyles,
} from "nsh/base";

// ---- Bars -------------------------------------------------------------------------------------

/** The track and the fill of a bar, in the tokens of the app. */
export const BAR_TRACK = "h-1.5 overflow-hidden rounded-full bg-muted";
export const BAR_INDICATOR = "h-1.5 rounded-full bg-primary";

/** The tones a bar carries: the primary amount, the warning share, the spent cap. */
export type BarTone = "primary" | "warning" | "destructive";

/**
 * One bar of the app over the native `Progress`: how far `value` is against `scale`; a small amount
 * stays visible (2 % at least) and nothing is drawn for none (the legacy `Bar`).
 */
export function Meter(props: { value: number; scale: number; tone?: BarTone; label?: string; wide?: boolean; trackClass?: string }) {
  const share = (): number => (props.scale > 0 && props.value > 0 ? Math.min(100, Math.max(2, Math.round((props.value / props.scale) * 100))) : 0);
  const tone = (): BarTone => props.tone ?? "primary";
  const indicatorToneClass = (): string =>
    tone() === "destructive"
      ? "h-1.5 rounded-full bg-destructive"
      : tone() === "warning"
        ? "h-1.5 rounded-full bg-warning"
        : BAR_INDICATOR;
  return (
    <Progress
      accessibilityLabel={props.label}
      value={share()}
      trackClass={`${props.trackClass ?? BAR_TRACK} ${props.wide === true ? "w-full" : "w-12"}`}
      indicatorClass={indicatorToneClass()}
      indicatorStyle={tone() === "warning" ? { backgroundColor: token("warning") } : tone() === "destructive" ? { backgroundColor: token("destructive") } : undefined}
    />
  );
}

/** One bar item. `cap` scales the bar against a limit instead of the biggest item; `warn` turns it to the warning tone. */
export interface BarItem {
  label: string;
  value: number;
  note: string;
  cap?: number;
  warn?: boolean;
}

interface BarRow {
  label: string;
  note: string;
  value: number;
  share: number;
  tone: "primary" | "warning";
}

/** Horizontal bars for a short list of amounts, drawn in one native `Plot` with `Bar`, axes and labels. */
export function Bars(props: { items: BarItem[]; format: (value: number) => string }) {
  const max = Math.max(...props.items.map((item) => item.value), 0);
  const scale = (item: BarItem): number => {
    const s = item.cap !== undefined && item.cap > 0 ? item.cap : max;
    return s > 0 ? s : 1;
  };
  const rows = (): BarRow[] =>
    props.items.map((item) => {
      const s = scale(item);
      const display = item.value <= 0 ? 0 : Math.min(s, Math.max(s * 0.02, item.value));
      return {
        label: item.label,
        note: item.note,
        value: item.value,
        share: s > 0 ? Math.min(100, Math.max(0, (display / s) * 100)) : 0,
        tone: item.warn === true ? "warning" : "primary",
      };
    });
  const summary = (): string => props.items.map((item) => `${item.label}: ${props.format(item.value)}`).join(", ");
  return (
    <View class="px-4 py-3" accessibilityLabel="bars">
      <Plot
        data={rows()}
        yScale={{ type: "band", paddingInner: 0.35, paddingOuter: 0.15 }}
        xScale={{ type: "linear", domain: [0, 100] }}
        colorScale={{ type: "ordinal", domain: ["primary", "warning"], range: [token("primary"), token("warning")] }}
        interactive={false}
        accessibilityLabel={summary()}
        class="w-full ml-28"
        style={{ height: Math.max(24, rows().length * 38) }}
      >
        <Bar value="share" color="tone" cornerRadii={4} />
        <PlotAxis
          placement="left"
          tickValues={rows().map((_, index) => index)}
          format={(index) => rows()[index]?.label ?? ""}
          labelClass="pr-2 text-xs text-foreground"
        />
        <PlotLabel
          texts={rows().map((row, index) => ({
            text: `${row.note === "" ? "" : `${row.note} · `}${props.format(row.value)}`,
            x: 100,
            y: index,
            align: "right",
            class: "pr-1 font-mono text-xs tabular-nums text-muted-foreground",
          }))}
        />
      </Plot>
    </View>
  );
}

// ---- Table ------------------------------------------------------------------------------------

/** One column of a `DataTable`. */
export interface TableColumn {
  label: string;
  /** The column's own classes (its width, its end alignment). */
  class?: string;
}

/**
 * A table of the app over the native `Table`: its columns, its rows and, per cell, the text or the
 * view the page gives. Screen readers get a table, a row and a column header, which a grid of
 * `View`s does not give them. A row keeps the density the page sets.
 */
export function DataTable(props: {
  label?: string;
  columns: readonly TableColumn[];
  rows: readonly (readonly (string | number | JSX.Element)[])[];
  /** The classes of the whole table. */
  class?: string;
  /** The classes of each body row (a hover state, the selected row). */
  rowClass?: string;
}) {
  return (
    <Table accessibilityLabel={props.label} class={`w-full flex-col ${props.class ?? ""}`}>
      <TableHeader>
        <TableRow class="border-b border-border">
          {props.columns.map((column) => (
            <TableHead class={`px-3 py-2 text-xs font-medium text-muted-foreground ${column.class ?? ""}`}>
              <Text class="text-xs font-medium text-muted-foreground">{column.label}</Text>
            </TableHead>
          ))}
        </TableRow>
      </TableHeader>
      <TableBody>
        {props.rows.map((row) => (
          <TableRow class={`border-b border-border/60 ${props.rowClass ?? ""}`}>
            {row.map((cell) => (
              <TableCell class="px-3 py-2">
                {typeof cell === "string" || typeof cell === "number" ? <Text class="text-sm text-foreground">{String(cell)}</Text> : cell}
              </TableCell>
            ))}
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}

// ---- Ring -------------------------------------------------------------------------------------

export type RingTone = "primary" | "success" | "warning" | "destructive";

const ringColor = (tone: RingTone): string =>
  tone === "success" ? token("success") : tone === "warning" ? token("warning") : token(tone === "destructive" ? "destructive" : "primary");

/** The progress ring over native `Plot` + `Arc` (a muted track and a round-capped arc), with its figure at the centre. */
export function Ring(props: { ratio: number; size: number; tone: RingTone; text: string; label: string; textClass?: string }) {
  const unit = props.size;
  const clamped = (): number => Math.max(0, Math.min(1, props.ratio));
  return (
    <View accessibilityLabel={props.label} class="relative items-center justify-center" style={{ width: unit, height: unit }}>
      <Plot
        data={[0]}
        interactive={false}
        accessibilityElementsHidden
        style={{ position: "absolute", left: 0, top: 0, width: unit, height: unit }}
      >
        <Arc
          startAngle={0}
          endAngle={2 * Math.PI}
          innerRadius="78%"
          outerRadius="100%"
          style={{ fill: token("muted") }}
        />
        <Arc
          startAngle={0}
          endAngle={2 * Math.PI * clamped()}
          innerRadius="78%"
          outerRadius="100%"
          cornerRadius={4}
          style={{ fill: ringColor(props.tone) }}
        />
      </Plot>
      <Text class={props.textClass ?? "text-sm font-semibold tabular-nums text-foreground"}>{props.text}</Text>
    </View>
  );
}
