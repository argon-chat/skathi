import { section, type Draft } from "./shared";

const entries: Draft[] = [
  {
    slug: "isolator",
    name: "isolator",
    kind: "namespace",
    summary:
      "Checks available levels and manages isolates. Use partition(id) to open a partition and partitions() to list IDs with data on disk.",
  },
  {
    slug: "isolate-partition",
    name: "IsolatePartition",
    kind: "type",
    summary:
      "Provides the partition’s cookies, reports bytes by kind with usage(), clears live data with clear(kinds?) and removes unused partitions with delete().",
  },
  {
    slug: "isolate-level",
    name: "IsolateLevel",
    kind: "object",
    summary: "Names the Low, Moderate and Max isolation levels.",
  },
  {
    slug: "isolate",
    name: "Isolate",
    kind: "class",
    summary: "Defines and loads plugin modules, sends messages, reads heap usage and terminates the VM.",
  },
  {
    slug: "isolate-module",
    name: "IsolateModule",
    kind: "class",
    summary: "Lists export names, reads live bindings and calls exported functions.",
  },
  {
    slug: "isolate-error",
    name: "IsolateError",
    kind: "class",
    summary: "Identifies a failed operation by error code and isolate ID and name.",
  },
];

export const isolator = section(
  "skathi:isolator",
  { worker: false, unreleased: true },
  entries.map((entry) => ({
    ...entry,
    link: { url: "/guides/isolates/", title: "Plugin isolates" },
  })),
);
