import { chartMarkdown, type ChartData } from "../lib/charts";

export interface Measurement extends ChartData {
  title: string;
  caption?: string | undefined;
}

/** Charts on docs pages, kept here so the pages' Markdown exports can print them as tables. */
export const measurements = {
  comparisonSize: {
    title: "Size on Windows",
    unit: "MiB",
    groups: [
      {
        label: "On disk",
        bars: [
          { label: "Skathi", note: "One exe", value: 73.8, highlight: true },
          { label: "Electron", note: "A folder with 73 files", value: 357, text: "357.0" },
          { label: "Tauri 2", note: "One exe and WebView2", value: 882.1 },
        ],
      },
      {
        label: "Download on a machine without the runtime",
        bars: [
          { label: "Skathi", value: 29.8, highlight: true },
          { label: "Electron", value: 155, text: "155.0" },
          { label: "Tauri 2", value: 282.2 },
        ],
      },
    ],
  },
  comparisonCalls: {
    title: "Native call, median of 5",
    unit: "µs",
    scale: "group",
    groups: [
      {
        label: "`add(a, b)`, per call",
        bars: [
          { label: "Skathi", note: "In the same process", value: 0.054, highlight: true },
          { label: "Electron", note: "In the main process over IPC", value: 117.8 },
          { label: "Tauri 2", note: "In the app process over IPC", value: 995.9 },
        ],
      },
      {
        label: "1 MiB to native code",
        unit: "ms",
        bars: [
          { label: "Skathi", value: 0.001, text: "<0.001", highlight: true },
          { label: "Electron", value: 1.18 },
          { label: "Tauri 2", value: 9.46 },
        ],
      },
    ],
  },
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
export function expandCharts(body: string): string {
  return body.replace(/<BarChart\s+\{\.\.\.measurements\.(\w+)\}\s*\/>/g, (tag, name: string) => {
    if (!isMeasurement(name)) throw new Error(`${tag} names no chart in src/data/measurements.ts.`);
    const chart: Measurement = measurements[name];
    return [chartMarkdown(chart, chart.title), chart.caption].filter(Boolean).join("\n\n");
  });
}
