import { defaultLocale, locales } from "../i18n";
import { chartMarkdown, type ChartData } from "../lib/charts";
import { comparisonCharts } from "./comparison";

export interface Measurement extends ChartData {
  title: string;
  caption?: string | undefined;
}

/** Charts on docs pages, kept here so the pages' Markdown exports can print them as tables. */
export const measurements = {
  ...comparisonCharts(defaultLocale.copy.charts),
  memoryLow: {
    title: 'The same app, `"default"` and `"low"`',
    unit: "MB",
    gain: "less",
    compare: "groups",
    groups: [
      {
        label: '`"default"`',
        bars: [
          { label: "Private bytes", value: 256 },
          { label: "Private working set", value: 119 },
          { label: "JS engine, committed", value: 64 },
          { label: "GPU driver and the rest", value: 134 },
        ],
      },
      {
        label: '`"low"`',
        highlight: true,
        bars: [
          { label: "Private bytes", value: 160 },
          { label: "Private working set", value: 79 },
          { label: "JS engine, committed", value: 29 },
          { label: "GPU driver and the rest", value: 74 },
        ],
      },
    ],
  },
  shippingLevers: {
    title: "What each lever saves",
    unit: "MB",
    better: "higher",
    groups: [
      {
        label: "",
        highlight: true,
        bars: [
          {
            label: "`icu-root` feature",
            note: "Costs: `Intl` formats in the root locale unless `icu.skpk` ships beside the payload",
            value: 9.1,
          },
          { label: "no `webgpu`", note: "Costs: WebGPU", value: 5.3 },
          { label: "no `audio`", note: "Costs: Web Audio", value: 5.1 },
          { label: "no `lottie`", note: "Costs: `<lottie>` and `<sk-sticker>`", value: 2.9 },
          { label: "`no-devtools`", note: "Costs: F12 and the devtools protocol", value: 1.6 },
        ],
      },
    ],
    caption: "Measured on a minimal embedder of 101.4 MB.",
  },
} satisfies Record<string, Measurement>;

export type MeasurementName = keyof typeof measurements;

function isMeasurement(name: string): name is MeasurementName {
  return Object.hasOwn(measurements, name);
}

/** Replaces `<BarChart {...measurements.name} />` with the chart as a Markdown table. */
export function expandCharts(body: string, lang = defaultLocale.lang): string {
  const locale = locales.find((item) => item.lang === lang);
  const charts =
    locale && locale !== defaultLocale ? { ...measurements, ...comparisonCharts(locale.copy.charts) } : measurements;
  return body.replace(/<BarChart\s+\{\.\.\.measurements\.(\w+)\}\s*\/>/g, (tag, name: string) => {
    if (!isMeasurement(name)) throw new Error(`${tag} names no chart in src/data/measurements.ts.`);
    const chart: Measurement = charts[name];
    return [chartMarkdown(chart, chart.title), chart.caption].filter(Boolean).join("\n\n");
  });
}
