import english from "../i18n/en/charts";

export type Gain = "faster" | "smaller" | "less";

/** How loud a gain is drawn: from `big` times better it runs hot, from `crit` it lands like a critical hit. */
export interface GainTiers {
  big?: number | undefined;
  crit?: number | undefined;
}

export interface GainLabel {
  text: string;
  tier: "normal" | "big" | "crit";
}

/** Labels take `code` in backticks. */
export interface ChartBar {
  label: string;
  value: number;
  /** The value as published when `String(value)` would change it, such as "57.0" or "<0.001". */
  text?: string | undefined;
  /** A footnote mark after the label. */
  sup?: string | undefined;
  /** A short line under the label, such as how it was done. */
  note?: string | undefined;
  highlight?: boolean | undefined;
}

export interface ChartGroup {
  label: string;
  sup?: string | undefined;
  bars: readonly ChartBar[];
  /** Overrides the chart's unit for this group; only with `scale: "group"`. */
  unit?: string | undefined;
  highlight?: boolean | undefined;
  /** A dashed line at the group's longest bar, with this tag. */
  marker?: string | undefined;
}

export interface ChartData {
  labels?: Pick<
    typeof english,
    "lower" | "higher" | "separate" | "separateWidened" | "widened" | "group" | "item" | "value"
  >;
  unit: string;
  groups: readonly ChartGroup[];
  better?: "lower" | "higher" | undefined;
  gain?: Gain | undefined;
  /**
   * `"groups"`: each bar against the bar of the same label in the first group.
   * `"bars"`: each bar against the first bar of its group.
   */
  compare?: "groups" | "bars" | undefined;
  /** `"group"` gives every group its own scale; the footnote says so. */
  scale?: "shared" | "group" | undefined;
  tiers?: GainTiers | undefined;
}

export interface ChartRow {
  label: string;
  sup: string | undefined;
  note: string | undefined;
  value: string;
  share: number;
  highlight: boolean;
  gain: GainLabel | undefined;
}

export interface ChartGroupLayout {
  label: string;
  sup: string | undefined;
  unit: string;
  highlight: boolean;
  marker: { text: string; share: number } | undefined;
  rows: ChartRow[];
}

export interface ChartLayout {
  groups: ChartGroupLayout[];
  /** The longest value label, in characters, to keep room for it after a full bar. */
  room: number;
  key: string;
  notes: string[];
}

const ratioFormat = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
const wholeFormat = new Intl.NumberFormat("en", { maximumFractionDigits: 0 });

export function codeParts(text: string): { text: string; code: boolean }[] {
  return text
    .split("`")
    .map((part, index) => ({ text: part, code: index % 2 === 1 }))
    .filter((part) => part.text !== "");
}

export function valueText(bar: ChartBar, unit: string): string {
  return `${bar.text ?? String(bar.value)}${unit ? ` ${unit}` : ""}`;
}

/** "17× faster" from 2× up, "37% less time" below, "12% more" when it got worse. */
export function gainText(
  from: number,
  to: number,
  gain: Gain = "faster",
  better: "lower" | "higher" = "lower",
): string {
  if (from === to) return "the same";
  const big = Math.max(from, to);
  const small = Math.min(from, to);
  const ratio = small === 0 ? Infinity : big / small;
  const less = Math.round((1 - small / big) * 100);
  const more = Math.round((ratio - 1) * 100);
  const improved = better === "lower" ? to < from : to > from;
  if (improved) {
    if (ratio >= 2 && Number.isFinite(ratio))
      return `${ratio < 10 ? ratioFormat.format(ratio) : wholeFormat.format(ratio)}× ${gain}`;
    if (better === "higher") return `${more}% ${gain === "faster" ? "faster" : "more"}`;
    return `${less}% ${gain === "faster" ? "less time" : gain}`;
  }
  if (better === "higher") return `${less}% ${gain === "faster" ? "slower" : "less"}`;
  return `${more}% ${gain === "faster" ? "more time" : gain === "smaller" ? "larger" : "more"}`;
}

export function gainLabel(
  from: number,
  to: number,
  gain: Gain = "faster",
  better: "lower" | "higher" = "lower",
  tiers: GainTiers = {},
): GainLabel {
  const improved = better === "lower" ? to < from : to > from;
  const small = Math.min(from, to);
  const ratio = improved && small > 0 ? Math.max(from, to) / small : 1;
  const tier = ratio >= (tiers.crit ?? 100) ? "crit" : ratio >= (tiers.big ?? 10) ? "big" : "normal";
  return { text: gainText(from, to, gain, better), tier };
}

function check(data: ChartData): void {
  if (data.groups.length === 0) throw new Error("A chart needs at least one group.");
  for (const group of data.groups) {
    if (group.bars.length === 0) throw new Error(`Chart group "${group.label}" has no bars.`);
    if (group.unit !== undefined && data.scale !== "group")
      throw new Error(`Chart group "${group.label}" has its own unit; give the chart scale="group".`);
    for (const bar of group.bars) {
      if (!Number.isFinite(bar.value) || bar.value < 0)
        throw new Error(`Bar "${bar.label}" in "${group.label}" needs a value of zero or more.`);
    }
  }
}

function baseline(data: ChartData, group: ChartGroup, index: number): ChartBar | undefined {
  if (data.compare === "bars") return index === 0 ? undefined : group.bars[0];
  if (data.compare === "groups") {
    const first = data.groups[0];
    if (!first || first === group) return undefined;
    const match = first.bars.find((bar) => bar.label === group.bars[index]?.label);
    if (!match) throw new Error(`Bar "${group.bars[index]?.label}" has no bar of that label in "${first.label}".`);
    return match;
  }
  return undefined;
}

export function layoutChart(data: ChartData): ChartLayout {
  check(data);
  const labels = data.labels ?? english;
  const better = data.better ?? "lower";
  const largest = (bars: readonly ChartBar[]): number => Math.max(...bars.map((bar) => bar.value));
  const shared = Math.max(...data.groups.map((group) => largest(group.bars)));
  let smallest = 1;
  const groups = data.groups.map((group): ChartGroupLayout => {
    const unit = group.unit ?? data.unit;
    const max = data.scale === "group" ? largest(group.bars) : shared;
    const share = (value: number): number => (max === 0 ? 0 : value / max);
    const rows = group.bars.map((bar, index): ChartRow => {
      const base = baseline(data, group, index);
      const row = {
        label: bar.label,
        sup: bar.sup,
        note: bar.note,
        value: valueText(bar, unit),
        share: share(bar.value),
        highlight: bar.highlight ?? group.highlight ?? false,
        gain: base ? gainLabel(base.value, bar.value, data.gain, better, data.tiers) : undefined,
      };
      if (bar.value > 0) smallest = Math.min(smallest, row.share);
      return row;
    });
    return {
      label: group.label,
      sup: group.sup,
      unit,
      highlight: group.highlight ?? false,
      marker: group.marker ? { text: group.marker, share: share(largest(group.bars)) } : undefined,
      rows,
    };
  });
  const units = [...new Set(groups.map((group) => group.unit))];
  const notes: string[] = [];
  const widened = smallest < 0.02;
  if (data.scale === "group") notes.push(widened ? labels.separateWidened : labels.separate);
  else if (widened) notes.push(labels.widened);
  return {
    groups,
    room: Math.max(...groups.flatMap((group) => group.rows.map((row) => row.value.length))),
    key: [units.length === 1 ? units[0] : undefined, labels[better]].filter(Boolean).join(" · "),
    notes,
  };
}

/** The chart as a Markdown table, for the pages' Markdown exports. */
export function chartMarkdown(data: ChartData, title?: string): string {
  const layout = layoutChart(data);
  const labels = data.labels ?? english;
  const cell = (text: string): string => text.replaceAll("|", "\\|");
  const lines = title ? [`**${cell(title)}** (${layout.key})`, ""] : [];
  const grouped = layout.groups.length > 1;
  lines.push(
    `| ${grouped ? `${cell(labels.group)} | ` : ""}${cell(labels.item)} | ${cell(labels.value)} |`,
    grouped ? "| --- | --- | --- |" : "| --- | --- |",
  );
  for (const group of layout.groups) {
    for (const row of group.rows) {
      const value = row.gain ? `${row.value} (${row.gain.text})` : row.value;
      const groupText = `${cell(group.label)}${group.sup ? ` [${group.sup}]` : ""}`;
      const barText = `${cell(row.label)}${row.sup ? ` [${row.sup}]` : ""}${row.note ? `, ${cell(row.note)}` : ""}`;
      lines.push(grouped ? `| ${groupText} | ${barText} | ${cell(value)} |` : `| ${barText} | ${cell(value)} |`);
    }
  }
  return lines.join("\n");
}
