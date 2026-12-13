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
      "Read or edit partition localStorage with asynchronous get, set, delete, keys and clear methods. A missing key returns null. A failed final write is reported in storageError on the isolate exit.",
  },
  {
    slug: "storage-grant",
    name: "StorageGrant",
    kind: "type",
    summary:
      "Grant localStorage with local, sessionStorage with session and IndexedDB with indexedDB. Use true for 5 MiB per Storage area or 64 MiB for IndexedDB, or { quota } in bytes. Each Web Storage area accepts up to 16 MiB and 16,384 entries. Exceeding these limits or the writer's byte budget throws QuotaExceededError. IndexedDB charges for keys, values, indexes, metadata and database files. A write transaction reserves 20 MiB of the isolate budget and allows up to 8 MiB of growth including page overhead. Only session works without a partition.",
  },
  {
    slug: "net-grant",
    name: "NetGrant",
    kind: "type",
    summary:
      "Use cache with a partition and at least one fetch pattern. Grant true for 32 MiB or { quota } in bytes. The cache holds up to 4,096 entries. Each hop requires a permitted URL. Cache hits need no DNS lookup. Resolved addresses are checked before connecting.",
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
