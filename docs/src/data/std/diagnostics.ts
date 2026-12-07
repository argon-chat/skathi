import { section, type Draft } from "./shared";

const OFF =
  "Diagnostics are off under `sk dev` and in debug hosts, unless the environment variable `SK_DIAGNOSTICS=1` is set. Off, [`diagnostics.enabled`](/std/diagnostics/) is `false`, the outbox takes nothing and host events still arrive.";

const drafts: Draft[] = [
  {
    slug: "diagnostics",
    name: "diagnostics",
    kind: "object",
    summary:
      "What an error reporter needs from the host: a durable outbox, host events for breadcrumbs, the device context, sessions and debug IDs.",
    declaration: true,
    notes: [
      "The module names no vendor. [`@skathi-native/sentry`](/guides/sentry/) is built on it; a reporter for another backend, or your own collector, uses the same calls.",
      OFF,
      "The host starts on the app's first call into the module: the session, the outbox's sender and the host events begin there. An app that never uses `diagnostics` gets no session files, sender thread or hooks.",
      "`consent` is the user's answer, kept across launches and shared with other instances of the app running at the same time. It is `true` until [`setConsent(false)`](/std/diagnostics-set-consent/).",
      "[`outbox`](/std/diagnostics-outbox-enqueue/) sends what you give it from a host thread, so a report survives being offline and the app closing. [`onHostEvent()`](/std/diagnostics-on-host-event/) reports console lines, requests, window changes and the outbox's answers. [`context()`](/std/diagnostics-context/) describes the machine and the app. [`session()`](/std/diagnostics-session/) says how the last launch ended.",
      "[`debugIds()`](/std/diagnostics-debug-ids/) and [`sourceSections()`](/std/diagnostics-source-sections/) let a reporter match stack frames to the source maps `sk publish` writes to `.sk/symbols` in the release folder.",
    ],
    examples: [
      {
        title: "Send a crash note to your own server",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

addEventListener("error", (event) => {
  const { app, os, runtime } = diagnostics.context();
  diagnostics.outbox.enqueue({
    url: "https://reports.example.com/errors",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ message: event.message, app: app.version, os: os.name, skathi: runtime.version }),
    category: "error",
  });
});`,
      },
    ],
    related: [
      "diagnostics-outbox-enqueue",
      "diagnostics-on-host-event",
      "diagnostics-context",
      "diagnostics-session",
      "diagnostics-set-consent",
    ],
    aliases: ["skathi:diagnostics", "Diagnostics", "error reporting", "crash reporting", "Sentry", "telemetry"],
  },
  {
    slug: "diagnostics-outbox-enqueue",
    name: "diagnostics.outbox.enqueue()",
    kind: "function",
    summary: "Writes a request to the outbox on disk; a host thread sends it until the server answers.",
    declaration: true,
    params: [
      { name: "entry.url", type: "string", description: "Where the request goes." },
      { name: "entry.headers", type: "Record<string, string>", description: "Request headers.", optional: true },
      {
        name: "entry.body",
        type: "string | ArrayBuffer | ArrayBufferView",
        description: "The request body, sent as it is.",
      },
      {
        name: "entry.category",
        type: "string",
        description:
          "What [`outbox.hold()`](/std/diagnostics-outbox-hold/) holds the entry by. Letters, digits, `-` and `_`, at most 32.",
      },
      {
        name: "entry.rewriteSentAt",
        type: "boolean",
        description:
          "When the body's first line is a JSON object with `sent_at`, the host sets it to the time of each send, as an RFC 3339 UTC string.",
        optional: true,
      },
    ],
    returns:
      "`true` when the entry was written; `false` when diagnostics are off or the user said no, and nothing is written.",
    notes: [
      "Entries are sent oldest first, from a host thread. The entry stays on disk until the server answers it, so it outlives a lost connection and the app closing.",
      "The host does not read the body. Each send's answer comes back as an `outbox` event to [`onHostEvent()`](/std/diagnostics-on-host-event/).",
      OFF,
    ],
    examples: [
      {
        title: "Queue a JSON report",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

const queued = diagnostics.outbox.enqueue({
  url: "https://reports.example.com/events",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ kind: "export-failed", at: Date.now() }),
  category: "event",
});`,
      },
    ],
    related: ["diagnostics-outbox-hold", "diagnostics-outbox-flush", "diagnostics-on-host-event"],
    aliases: ["diagnostics.outbox", "Outbox", "OutboxEntry", "offline queue", "durable queue"],
  },
  {
    slug: "diagnostics-outbox-hold",
    name: "diagnostics.outbox.hold()",
    kind: "function",
    summary: "Sends nothing of a category until a given time, as a server's rate limit asks.",
    declaration: true,
    params: [
      { name: "category", type: "string", description: "The `category` the entries were enqueued with." },
      { name: "until", type: "number", description: "Milliseconds since the epoch." },
    ],
    returns: "Nothing.",
    notes: [
      "Entries of the category stay in the outbox and go out after `until`. Other categories are sent as usual.",
      "Read the limit from the `headers` of an `outbox` host event, in whatever form your server gives it.",
    ],
    examples: [
      {
        title: "Honour Retry-After",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

diagnostics.onHostEvent((event) => {
  if (event.type !== "outbox" || event.status !== 429) return;
  const seconds = Number(event.headers["retry-after"] ?? 60);
  diagnostics.outbox.hold(event.category, Date.now() + seconds * 1000);
});`,
      },
    ],
    related: ["diagnostics-outbox-enqueue", "diagnostics-on-host-event"],
    aliases: ["rate limit", "Retry-After", "backoff"],
  },
  {
    slug: "diagnostics-outbox-flush",
    name: "diagnostics.outbox.flush()",
    kind: "function",
    summary: "Waits until the outbox has sent everything it can send now.",
    declaration: true,
    params: [
      {
        name: "timeout",
        type: "number",
        description: "Milliseconds to wait at most.",
        optional: true,
        default: "2000",
      },
    ],
    returns: "A promise of `true` when nothing sendable is left, or `false` when the timeout passed first.",
    notes: [
      "Entries waiting out a failed send's backoff or a [`hold()`](/std/diagnostics-outbox-hold/) are not sendable now: `flush()` does not wait for them.",
    ],
    examples: [
      {
        title: "Send before a restart",
        lang: "ts",
        code: `import { app } from "skathi:app";
import { diagnostics } from "skathi:diagnostics";

await diagnostics.outbox.flush(1000);
app.restart();`,
      },
    ],
    related: ["diagnostics-outbox-enqueue"],
    aliases: ["flush"],
  },
  {
    slug: "diagnostics-on-host-event",
    name: "diagnostics.onHostEvent()",
    kind: "function",
    summary:
      "Calls a listener with each event the host reports: console lines, requests, window changes and outbox answers.",
    declaration: true,
    params: [
      {
        name: "listener",
        type: "(event: HostEvent) => void",
        description: "Called with each event, in order, from the next turn on.",
      },
    ],
    returns: "A function that removes the listener.",
    notes: [
      '`"console"`: a line the console printed, with its `level` and the `message` as printed, the user\'s home folder in it as `~`.',
      '`"http"`: a `fetch` or XHR request (`api`), with `method`, `url` without the query, the fragment or a `user:password@` and with the user\'s home folder as `~`, `status` (0 when there was no response) and `duration` in milliseconds.',
      '`"app.lifecycle"`: a window opened, gained or lost focus, was minimized or restored, or a pop-out closed. `window` is `"main"` for the primary window, else the pop-out\'s id.',
      '`"outbox"`: the answer to one send from the outbox, with the entry\'s `category`, the `status` (0 when there was no response) and the response `headers`, with lower-case names.',
      "Every event has a `timestamp` in milliseconds since the epoch. The host reports these itself, so a reporter never wraps `console`, `fetch` or `addEventListener`.",
    ],
    examples: [
      {
        title: "Keep the last console lines for a bug report",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

const recent: string[] = [];
diagnostics.onHostEvent((event) => {
  if (event.type !== "console") return;
  recent.push(\`[\${event.level}] \${event.message}\`);
  if (recent.length > 50) recent.shift();
});`,
      },
    ],
    related: ["diagnostics", "diagnostics-outbox-hold"],
    aliases: ["HostEvent", "ConsoleHostEvent", "HttpHostEvent", "LifecycleHostEvent", "OutboxHostEvent", "breadcrumbs"],
  },
  {
    slug: "diagnostics-context",
    name: "diagnostics.context()",
    kind: "function",
    summary: "The machine, the GPU, the app, the Skathi host and the locale, as an error report describes them.",
    declaration: true,
    returns: "A new `DiagnosticsContext` object, read when it is called.",
    notes: [
      '`os`: the system\'s `name` (`"Windows"`, `"macOS"`, or the Linux distribution\'s name), its `version` and, on Linux, the `kernelVersion`.',
      '`device`: the machine\'s `arch` (`"x64"` or `"arm64"`, an x64 host under emulation included), the `cpu`, the number of `cores`, the bytes of `memory`, and the primary window\'s `screen` in CSS pixels with its `scale`.',
      "`gpu`: the adapter the primary window renders with, where the renderer names it: `name`, `vendor`, `driver` and whether it is a `software` renderer.",
      "`app`: the app's `name`, `version`, `startTime` in milliseconds since the epoch, and `build`, the SHA-256 of the app's package in hex, absent under `sk dev`.",
      '`runtime`: the Skathi `version` of the host, its `edition`, and `engine`, `"aot"` while the app\'s code runs from its native image and `"jit"` otherwise.',
      "`culture`: the `locale` and the `timeZone`.",
    ],
    examples: [
      {
        title: "Describe the machine in a support ticket",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

const { os, device, gpu, runtime } = diagnostics.context();
export const summary = \`\${os.name} \${os.version}, \${device.arch}, \${gpu?.name ?? "unknown GPU"}, Skathi \${runtime.version} (\${runtime.engine})\`;`,
      },
    ],
    related: ["diagnostics", "runtime", "os"],
    aliases: ["DiagnosticsContext", "device context", "GPU", "payload hash"],
  },
  {
    slug: "diagnostics-session",
    name: "diagnostics.session()",
    kind: "function",
    summary: "This launch's session, and whether the launch before it closed cleanly.",
    declaration: true,
    returns:
      "`{ current, previous }`. `current` has a random UUID `id`, new each launch, `started` in milliseconds since the epoch, and the `data` last passed to [`updateSession()`](/std/diagnostics-update-session/), `null` before. `previous` is the same for the launch before, with `status` and `ended`, or `null` on the first launch.",
    notes: [
      '`previous.status` is `"exited"` when that launch closed cleanly and `"abnormal"` when it ended any other way: a crash, a kill, a power loss. `ended` is when it closed, `null` for an abnormal end.',
      "A launch still running in another instance of the app is never `previous`, and each launch is `previous` once. When several ended since, `previous` is the latest abnormal one, else the latest.",
    ],
    examples: [
      {
        title: "Offer to restore work after a crash",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

const { previous } = diagnostics.session();
export const offerRestore = previous?.status === "abnormal";`,
      },
    ],
    related: ["diagnostics-update-session", "diagnostics"],
    aliases: ["Session", "PreviousSession", "release health", "crash detection", "abnormal exit"],
  },
  {
    slug: "diagnostics-update-session",
    name: "diagnostics.updateSession()",
    kind: "function",
    summary: "Keeps JSON data with this launch's session, for the next launch to read.",
    declaration: true,
    params: [{ name: "data", type: "unknown", description: "A JSON value; it replaces what was kept before." }],
    returns: "Nothing.",
    notes: [
      "The next launch reads it as `previous.data` from [`session()`](/std/diagnostics-session/), whether this launch closes cleanly or not.",
    ],
    examples: [
      {
        title: "Remember the open document",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

export function documentOpened(path: string): void {
  diagnostics.updateSession({ document: path });
}`,
      },
    ],
    related: ["diagnostics-session"],
    aliases: ["session data"],
  },
  {
    slug: "diagnostics-set-consent",
    name: "diagnostics.setConsent()",
    kind: "function",
    summary: "Records whether the user agrees to send reports; the host keeps the answer across launches.",
    declaration: true,
    params: [{ name: "consent", type: "boolean", description: "The user's answer." }],
    returns: "Nothing.",
    notes: [
      "`false` drops what the outbox holds, and [`outbox.enqueue()`](/std/diagnostics-outbox-enqueue/) takes nothing more until `setConsent(true)`. `diagnostics.consent` reads the answer.",
    ],
    examples: [
      {
        title: "Ask once",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

declare function askToSendReports(): Promise<boolean>;

if (diagnostics.consent) diagnostics.setConsent(await askToSendReports());`,
      },
    ],
    related: ["diagnostics", "diagnostics-outbox-enqueue"],
    aliases: ["diagnostics.consent", "consent", "opt out", "privacy"],
  },
  {
    slug: "diagnostics-debug-ids",
    name: "diagnostics.debugIds()",
    kind: "function",
    summary: "The debug ID of each of the app's scripts, as `sk publish` wrote them into `symbols/`.",
    declaration: true,
    returns:
      '`{ "sk://app.prod.js": "<uuid>" }`: the URL the script runs under, as stack frames name it, and its debug ID. Empty without a package, as under `sk dev`.',
    notes: [
      "`sk publish` writes the bundle, its source map with the same debug ID and a `manifest.json` to `.sk/symbols` in the release folder (`dist/release/.sk/symbols` by default). None of it ships; the manifest also has the `build` that [`context()`](/std/diagnostics-context/) reports. A reporter sends the IDs with each error so its backend picks the right source map.",
    ],
    examples: [
      {
        title: "Attach the debug IDs to a report",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

export const images = Object.entries(diagnostics.debugIds()).map(([url, id]) => ({ url, id }));`,
      },
    ],
    related: ["diagnostics-source-sections", "diagnostics"],
    aliases: ["debug ID", "source map", "symbols"],
  },
  {
    slug: "diagnostics-source-sections",
    name: "diagnostics.sourceSections()",
    kind: "function",
    summary: "Where the frames of an app compiled ahead of time sit in `sk://app.prod.js`.",
    declaration: true,
    returns:
      "A list of sections, empty under the JIT. Lines `firstLine` to `lastLine` of the script the engine calls `url` are `target`'s, moved down by `lineOffset`: a frame at `url:line:column` in that range is `target:(line - lineOffset):column`.",
    notes: [
      "While the app's code runs from its [native image](/guides/aot/), stack frames name the image's input script instead of `sk://app.prod.js`. Map them back before matching them to the source map.",
    ],
    examples: [
      {
        title: "Map a frame back to the bundle",
        lang: "ts",
        code: `import { diagnostics } from "skathi:diagnostics";

export function toBundle(url: string, line: number): { url: string; line: number } {
  for (const s of diagnostics.sourceSections())
    if (s.url === url && line >= s.firstLine && line <= s.lastLine) return { url: s.target, line: line - s.lineOffset };
  return { url, line };
}`,
      },
    ],
    related: ["diagnostics-debug-ids", "runtime-is-aot"],
    aliases: ["SourceSection", "AOT stack frames"],
  },
];

export const diagnostics = section(
  "skathi:diagnostics",
  { worker: false },
  drafts.map((d): Draft => ({ since: "0.12.0", ...d })),
);
