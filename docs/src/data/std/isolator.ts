import { section, type Draft } from "./shared";

const entries: Draft[] = [
  {
    slug: "isolator",
    name: "isolator",
    kind: "namespace",
    summary:
      "Creates isolates with create(options), reports what a level supports with supports(level) and lists the live ones with list(). partition(id) opens a partition and partitions() lists the IDs with data on disk.",
  },
  {
    slug: "isolate-level",
    name: "IsolateLevel",
    kind: "object",
    summary:
      'Names the three levels: Low ("realm") in the app’s VM, Moderate ("vm") in a VM and thread of its own, Max ("process") in a helper process.',
  },
  {
    slug: "isolate",
    name: "Isolate",
    kind: "class",
    notes: [
      "Use `onnetwork` or listen for `network` to review a [refused certificate](/guides/isolates/#certificate-pins). The app receives the origin and SHA-256 fingerprint. The isolate cannot see the event.",
    ],
    summary:
      "Defines and imports modules, evaluates scripts, exchanges messages, reads memory use and terminates the isolate. exited resolves with the reason it ended.",
  },
  {
    slug: "isolate-module",
    name: "IsolateModule",
    kind: "class",
    summary: "Lists export names, reads a cloned value with get(name) and calls an exported function with call(name).",
  },
  {
    slug: "isolate-error",
    name: "IsolateError",
    kind: "class",
    summary: "Identifies a failed operation by error code and by the isolate’s ID and name.",
  },
  {
    slug: "storage-grant",
    name: "StorageGrant",
    kind: "type",
    summary:
      "Grants localStorage with local, sessionStorage with session and IndexedDB with indexedDB. Use true for the default quota (5 MiB per Storage area, 64 MiB for IndexedDB) or { quota } in bytes. Only session works without a partition.",
  },
  {
    slug: "net-grant",
    name: "NetGrant",
    kind: "type",
    summary:
      "Grants fetch and websocket by URLPattern, tcp by host and port rule, a cookie jar of the isolate’s own with cookies, and an HTTP cache with cache: true for 32 MiB or { quota } in bytes. The cache needs a partition and a fetch pattern.",
  },
  {
    slug: "isolate-partition",
    name: "IsolatePartition",
    kind: "type",
    summary:
      "The app’s handle to a partition: its cookies and local storage, bytes by kind with usage(), clear(kinds?) for live data and delete() for a partition no isolate holds.",
  },
  {
    slug: "isolate-local",
    name: "IsolateLocal",
    kind: "type",
    summary:
      "Reads and edits a partition’s localStorage with asynchronous get, set, delete, keys and clear. A missing key returns null.",
  },
];

export const isolator = section(
  "skathi:isolator",
  { worker: false },
  entries.map((entry) => ({
    since: "0.13.0" as const,
    ...entry,
    link: { url: "/guides/isolates/", title: "Isolates" },
  })),
);
