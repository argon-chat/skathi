import type { LandingCopy } from "../i18n";
import { fetchStats } from "./stats";

export const landingStats = fetchStats();

export function benchmarks(copy: LandingCopy["bench"]) {
  return [
    {
      id: "call",
      ...copy.call,
      max: 995.9,
      rows: [
        { name: "Skathi", value: 0.054, label: "0.054 µs", how: copy.call.skathi },
        { name: "Electron", value: 117.8, label: "117.8 µs", how: copy.call.electron },
        { name: "Tauri 2", value: 995.9, label: "995.9 µs", how: copy.call.tauri },
      ],
    },
    {
      id: "bytes",
      ...copy.bytes,
      max: 9.46,
      rows: [
        { name: "Skathi", value: 0.001, label: "<0.001 ms", how: copy.bytes.skathi },
        { name: "Electron", value: 1.18, label: "1.18 ms", how: copy.bytes.electron },
        { name: "Tauri 2", value: 9.46, label: "9.46 ms", how: copy.bytes.tauri },
      ],
    },
    {
      id: "memory",
      ...copy.memory,
      max: 363.8,
      rows: [
        { name: "Skathi", value: 116.4, label: "116.4 MiB", how: copy.memory.skathi },
        { name: "Electron", value: 311.6, label: "311.6 MiB", how: copy.memory.electron },
        { name: "Tauri 2", value: 363.8, label: "363.8 MiB", how: copy.memory.tauri },
      ],
    },
  ] as const;
}
