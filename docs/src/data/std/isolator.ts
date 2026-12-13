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
      "Provides the partition’s cookies and local storage, reports bytes by kind with usage(), clears live data with clear(kinds?) and removes unused partitions with delete().",
  },
  {
    slug: "isolate-local",
    name: "IsolateLocal",
    kind: "type",
    summary:
      "Read or edit partition localStorage with asynchronous get, set, delete, keys and clear methods. A missing key returns null.",
  },
  {
    slug: "storage-grant",
    name: "StorageGrant",
    kind: "type",
    summary:
      "Grant localStorage with local, sessionStorage with session and IndexedDB with indexedDB. Use true for 5 MiB per Storage area or 64 MiB for IndexedDB, or { quota } in bytes. Web Storage accepts up to 64 MiB. Only session works without a partition.",
  },
  {
    slug: "net-grant",
    name: "NetGrant",
    kind: "type",
    summary:
      "Use cache with a partition and at least one fetch pattern. Grant true for 32 MiB or { quota } in bytes. Every redirect and cache hit requires a permitted URL and address.",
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
