// Usage visuals over the native chart layer: the donut gauge (`Plot` + `Arc`) and the share donut
// (`Plot` + `Pie`) with their legend, plus the ratio and tone helpers both usage pages share.
// Colours come from the app's tokens, so the theme decides light and dark.
import { signal, Text, token, View, type JSX } from "nsh";
import { HoverCard } from "nsh/base";
import { Arc, Pie, Plot } from "nsh/base/plot";
import { t } from "../store";
import { round } from "./kit";

export type DonutTone = "primary" | "success" | "warning" | "destructive";

/** A ratio clamped to 0..1; a value that is not a finite number counts as none. */
export const clampRatio = (ratio: number): number =>
  Number.isFinite(ratio) ? Math.max(0, Math.min(1, ratio)) : 0;

/** A ratio as the whole percentage a gauge shows at its centre. */
export const pct = (ratio: number): number => Math.round(clampRatio(ratio) * 100);

/** Used share of a quota window: the provider reports what is left, the gauge shows what is spent. */
export const quotaUsedRatio = (remaining: number): number =>
  clampRatio(1 - (Number.isFinite(remaining) ? remaining : 0));

/** The tone a used share carries: destructive near the cap, warning past two thirds, success below. */
export const toneByRatio = (usedRatio: number): DonutTone => {
  const used = clampRatio(usedRatio);
  return used >= 0.85 ? "destructive" : used >= 0.65 ? "warning" : "success";
};

/** The tone of a quota window from its remaining share (15 % or less destructive, 35 % or less warning). */
export const quotaTone = (remaining: number): DonutTone => toneByRatio(quotaUsedRatio(remaining));

/** The token a share slice may take. */
export type ShareColor = DonutTone | "chart-1" | "chart-2" | "chart-3" | "chart-4" | "chart-5";

/** The palette share slices take in order when a row carries no colour of its own. */
export const SHARE_PALETTE: readonly ShareColor[] = ["chart-1", "chart-2", "chart-3", "chart-4", "chart-5"];

/** The colour of a slice, deterministic by its index when the row has none. */
export const shareColor = (index: number, color?: ShareColor): ShareColor =>
  color ?? SHARE_PALETTE[((index % SHARE_PALETTE.length) + SHARE_PALETTE.length) % SHARE_PALETTE.length]!;

/** One row of a share donut and its legend. */
export interface ShareRow {
  key: string;
  label: string;
  value: number;
  color?: ShareColor;
  /** A short note beside the label in the legend (tasks, account, plan). */
  meta?: string;
}

/**
 * A percentage gauge: a full muted track and the value arc sweeping from twelve o'clock, the figure
 * at the centre, the name and caption under the ring, and an optional `HoverCard` with the detail.
 */
export function DonutGauge(props: {
  ratio: number;
  label: string;
  valueText: string;
  caption?: string;
  tone?: DonutTone;
  size?: number;
  tooltip?: JSX.Element;
  accessibilityLabel: string;
}) {
  const unit = (): number => props.size ?? 96;
  const tone = (): DonutTone => props.tone ?? "primary";
  const ratio = (): number => clampRatio(props.ratio);
  const spoken = (): string => [props.label, props.valueText, props.caption ?? ""].filter((part) => part !== "").join(" · ");
  const face = (
    <View
      accessibilityLabel={props.accessibilityLabel}
      accessibilityValue={{ min: 0, max: 100, now: pct(ratio()), text: spoken() }}
      class="items-center gap-1.5"
    >
      <View class="relative items-center justify-center" style={{ width: unit(), height: unit() }}>
        <Plot
          data={[0]}
          interactive={false}
          accessibilityElementsHidden
          style={{ position: "absolute", left: 0, top: 0, width: unit(), height: unit() }}
        >
          <Arc startAngle={0} endAngle={2 * Math.PI} innerRadius="74%" outerRadius="100%" style={{ fill: token("muted") }} />
          <Arc
            startAngle={0}
            endAngle={2 * Math.PI * ratio()}
            innerRadius="74%"
            outerRadius="100%"
            cornerRadius={5}
            style={{ fill: token(tone()) }}
          />
        </Plot>
        <Text class="text-base font-semibold tabular-nums text-foreground">{props.valueText}</Text>
      </View>
      <Text class="max-w-full text-center text-xs font-medium text-foreground">{props.label}</Text>
      {props.caption === undefined || props.caption === "" ? null : (
        <Text class="max-w-full text-center text-xs tabular-nums text-muted-foreground">{props.caption}</Text>
      )}
    </View>
  );
  if (props.tooltip === undefined) return face;
  return (
    <HoverCard
      openDelay={250}
      closeDelay={120}
      placement="bottom"
      align="center"
      popupClass={`w-64 border border-border bg-popover p-2.5 shadow-md ${round("card")}`}
      trigger={face}
    >
      {props.tooltip}
    </HoverCard>
  );
}

/**
 * A donut of shares: one slice per positive row, coloured from the app tokens, a lift and dim on
 * hover with a tooltip, the total at the centre and a legend with colour, label, value and share.
 * With no positive row it shows the honest empty state instead of a broken plot.
 */
export function ShareDonut(props: {
  rows: ShareRow[];
  centerText?: string;
  centerCaption?: string;
  format: (value: number) => string;
  accessibilityLabel: string;
  size?: number;
}) {
  const hovered = signal<ShareRow | null>(null);
  const unit = (): number => props.size ?? 128;
  const total = (): number =>
    props.rows.reduce((sum, row) => sum + (Number.isFinite(row.value) && row.value > 0 ? row.value : 0), 0);
  const share = (value: number): number => (total() > 0 ? Math.round((value / total()) * 100) : 0);
  const domain = (): string[] => props.rows.map((row) => row.key);
  const range = (): string[] => props.rows.map((row, index) => token(shareColor(index, row.color)));
  const centerLabel = (): string => props.centerText ?? props.format(total());
  const centerSpoken = (): string => {
    const row = hovered();
    if (row === null) return props.centerCaption === undefined ? centerLabel() : `${centerLabel()} · ${props.centerCaption}`;
    return `${row.label} · ${props.format(row.value)} · ${share(row.value)}%`;
  };
  const tooltip = (): JSX.Element | undefined => {
    const row = hovered();
    if (row === null) return undefined;
    return (
      <View class={`border border-border bg-popover px-2 py-1 shadow-md ${round("control")}`}>
        <Text class="font-mono text-xs font-medium tabular-nums text-popover-foreground">
          {`${row.label} · ${props.format(row.value)} · ${share(row.value)}%`}
        </Text>
      </View>
    );
  };

  return (
    <View class="min-w-0 w-full" accessibilityLabel={props.accessibilityLabel}>
      {total() > 0 ? (
        <View class="min-w-0 flex-row flex-wrap items-center gap-4">
          <View class="relative shrink-0 items-center justify-center" style={{ width: unit(), height: unit() }}>
            <Plot
              data={props.rows}
              colorScale={{ type: "ordinal", domain: domain(), range: range() }}
              accessibilityLabel={props.accessibilityLabel}
              accessibilityValue={{ text: centerSpoken() }}
              onHoverChange={({ index }) => hovered.set(index === null ? null : (props.rows[index] ?? null))}
              tooltipContent={tooltip()}
              tooltipPlacement="pointer"
              class="h-full w-full"
            >
              <Pie<ShareRow>
                value="value"
                color="key"
                innerRadius="62%"
                outerRadius="100%"
                padAngle={0.03}
                cornerRadius={4}
                hoverLift={5}
                hoverDim={0.45}
                sliceStyle={{ stroke: token("card"), strokeWidth: 2 }}
              />
            </Plot>
            <View class="absolute inset-0 items-center justify-center" style={{ pointerEvents: "none" }}>
              <View class="items-center gap-0.5">
                <Text class="font-mono text-sm font-semibold tabular-nums text-foreground">{centerLabel()}</Text>
                {props.centerCaption === undefined || props.centerCaption === "" ? null : (
                  <Text class="text-xs text-muted-foreground">{props.centerCaption}</Text>
                )}
              </View>
            </View>
          </View>
          <View class="min-w-[10rem] flex-1 gap-1.5">
            {props.rows.map((row, index) => (
              <View
                accessibilityLabel={`usage-legend ${row.key}`}
                class={`min-w-0 flex-row items-center gap-2 px-1 py-0.5 ${round("chip")}`}
              >
                <View class="size-2.5 shrink-0 rounded-full" style={{ backgroundColor: token(shareColor(index, row.color)) }} />
                <View class="min-w-0 flex-1 flex-row items-baseline gap-1.5">
                  <Text class="min-w-0 flex-1 truncate text-xs text-foreground">{row.label}</Text>
                  {row.meta === undefined || row.meta === "" ? null : (
                    <Text class="shrink-0 text-xs text-muted-foreground">{row.meta}</Text>
                  )}
                </View>
                <Text class="shrink-0 font-mono text-xs tabular-nums text-foreground">{props.format(row.value)}</Text>
                <Text class="w-10 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{`${share(row.value)}%`}</Text>
              </View>
            ))}
          </View>
        </View>
      ) : (
        <View class={`border border-border/60 bg-card/70 px-3 py-2.5 ${round("card")}`} accessibilityLabel={`${props.accessibilityLabel}-empty`}>
          <Text class="text-xs text-muted-foreground">{t("usage.noData")}</Text>
        </View>
      )}
    </View>
  );
}
