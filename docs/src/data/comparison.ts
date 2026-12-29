import type english from "../i18n/en/charts";
import type { Measurement } from "./measurements";

export function comparisonCharts(labels: typeof english) {
  return {
    comparisonSize: {
      title: labels.size.title,
      labels,
      unit: "MiB",
      groups: [
        {
          label: labels.size.disk,
          bars: [
            { label: "Skathi", note: labels.size.skathi, value: 73.8, highlight: true },
            { label: "Electron", note: labels.size.electron, value: 357, text: "357.0" },
            { label: "Tauri 2", note: labels.size.tauri, value: 882.1 },
          ],
        },
        {
          label: labels.size.download,
          bars: [
            { label: "Skathi", value: 29.8, highlight: true },
            { label: "Electron", value: 155, text: "155.0" },
            { label: "Tauri 2", value: 282.2 },
          ],
        },
      ],
    },
    comparisonCalls: {
      title: labels.calls.title,
      labels,
      unit: "µs",
      scale: "group",
      groups: [
        {
          label: labels.calls.add,
          bars: [
            { label: "Skathi", note: labels.calls.skathi, value: 0.054, highlight: true },
            { label: "Electron", note: labels.calls.electron, value: 117.8 },
            { label: "Tauri 2", note: labels.calls.tauri, value: 995.9 },
          ],
        },
        {
          label: labels.calls.bytes,
          unit: "ms",
          bars: [
            { label: "Skathi", value: 0.001, text: "<0.001", highlight: true },
            { label: "Electron", value: 1.18 },
            { label: "Tauri 2", value: 9.46 },
          ],
        },
      ],
    },
  } satisfies Record<string, Measurement>;
}
