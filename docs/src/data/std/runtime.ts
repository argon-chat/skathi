import { importLine, section, type Module } from "./shared";

const inWorker: Module = {
  worker: true,
  workerNote: "There `gc` collects and measures the worker's own heap, and its `pressure` event fires as on the page.",
};

export const runtime = section("skathi:runtime", inWorker, [
  {
    slug: "runtime",
    name: "runtime",
    kind: "object",
    summary: "The Skathi version of the host and the optional parts it was built with.",
    declaration: ["runtime", "Runtime.isAot", "Runtime.isSingleFile"],
    notes: [
      '`runtime.version` is the version of Skathi the host was built from, for example `"0.7.0"`. It is not the app\'s own version, which is [`app.getVersion()`](/std/app-get-version/).',
      '`runtime.edition` is the set of APIs the host was built for: `"desktop"`, `"iot"` or `"mobile"`. It is the `edition` in the app\'s sk.config.json, `"desktop"` unless set; [Editions](/guides/editions/) says what each one carries.',
      "`runtime.features` names the optional parts this host has: `audio`, `spatial-audio`, `storages`, `clipboard`, `indexeddb`, `webgpu`, `lottie`, `video`, `hotkeys`, `gamepad`, `webview`, `battery`, `ffi`, `fs`, `sqlite`, `process`, `serial`, `hid`, `usb`, `sockets`, `tray`, `notifications`, `dialogs`, `share`, `webauthn`, `media-session`, `capture`, `network`, `badge`, `power`, `xdg-portal`, `keyring`, `devtools`, `native-aot`, `no-jsc`, `no-jit`, `no-wasm`. A name is in the set only when the host was built with that part.",
      "An embedder chooses the features ([Features](/embedding/features/)). The desktop hosts `sk build` uses have the default set, and the iot hosts the set of their [edition](/guides/editions/).",
      "Use `features` for diagnostics and bug reports. To decide whether to call an API, test the API itself (`typeof localStorage`, `appHotkeys.available`), as on the web.",
      "`Runtime` is the class of `runtime`. It has no constructor to call; it carries the static methods [`Runtime.isAot()`](/std/runtime-is-aot/) and [`Runtime.isSingleFile()`](/std/runtime-is-single-file/).",
      "[`runtime.memoryUsage()`](/std/runtime-memory-usage/) tells how much memory the app uses.",
    ],
    examples: [
      {
        title: "Collect a diagnostics report",
        lang: "ts",
        code: `import { app } from "skathi:app";
import { os } from "skathi:os";
import { Runtime, runtime } from "skathi:runtime";

export const report = {
  app: app.getVersion(),
  skathi: runtime.version,
  features: [...runtime.features],
  aot: Runtime.isAot(),
  os: \`\${os.platform} \${os.release} \${os.arch}\`,
};`,
      },
      {
        title: "Name a missing part in an error message",
        lang: "ts",
        code: `import { runtime } from "skathi:runtime";

export function describeMissingVideo(): string {
  return runtime.features.has("video")
    ? "This file could not be played."
    : \`Skathi \${runtime.version} on this host was built without video.\`;
}`,
      },
    ],
    related: ["runtime-is-aot", "runtime-is-single-file", "runtime-memory-usage", "app-get-version", "os"],
    aliases: [
      "skathi:runtime",
      "Runtime",
      "runtime.version",
      "runtime.edition",
      "runtime.features",
      "Skathi version",
      "host features",
      "feature detection",
    ],
  },
  {
    slug: "runtime-is-aot",
    name: "Runtime.isAot()",
    kind: "function",
    summary: "Tells whether the app's code is running from its native image.",
    declaration: true,
    returns: "`true` while the app's code runs from its [native image](/guides/aot/), else `false`.",
    notes: [
      "The result is available as soon as the entry module starts, before the app mounts or awaits a promise.",
      "It is `false` under `sk dev` and in a build made with `--no-aot`.",
      "A Mini build also reports `native-aot`, `no-jsc`, `no-jit` and `no-wasm` in [`runtime.features`](/std/runtime/).",
    ],
    examples: [
      {
        title: "Log how the app's code runs",
        lang: "ts",
        code: `import { Runtime } from "skathi:runtime";

console.info(Runtime.isAot() ? "Running from the native image" : "Running the bundle");`,
      },
    ],
    related: ["runtime", "runtime-is-single-file"],
    aliases: ["Runtime.isAot", "isAot", "AOT", "Mini", "native image"],
  },
  {
    slug: "runtime-is-single-file",
    name: "Runtime.isSingleFile()",
    kind: "function",
    summary: "Tells whether the app needs no file beside its executable.",
    declaration: true,
    returns:
      "`true` when the payload is inside the executable and there are no asset packs, no `icu.skpk` and no native image file to load.",
    notes: [
      "A macOS `.app` bundle counts as one file, including the signed Mini image libraries in `Contents/Frameworks`.",
      'On Windows and Linux, [Mini AOT](/guides/aot/#what-you-ship) embeds workers and audio worklets in the published executable with `"publishSingleFile": true`. If they ship as separate libraries, this method returns `false`.',
      "It returns `false` under `sk dev` or for a payload read from a file.",
    ],
    examples: [
      {
        title: "Choose how to update the app",
        lang: "ts",
        code: `import { Runtime } from "skathi:runtime";

export function updateStrategy(): "replace-executable" | "replace-folder" {
  return Runtime.isSingleFile() ? "replace-executable" : "replace-folder";
}`,
      },
    ],
    related: ["runtime", "runtime-is-aot", "app-restart"],
    aliases: ["Runtime.isSingleFile", "isSingleFile", "single file", "portable", "asset packs"],
  },
  {
    slug: "runtime-memory-usage",
    name: "runtime.memoryUsage()",
    kind: "function",
    since: "0.11.0",
    summary: "How much memory the app uses, in bytes, in the shape of Node's `process.memoryUsage()`.",
    syntax: `${importLine("skathi:runtime", "runtime")}

runtime.memoryUsage(): MemoryUsage

interface MemoryUsage {
  rss: number        // the process's resident memory
  heapTotal: number  // the JS heap, reserved
  heapUsed: number   // the JS heap, in use
  external: number   // held outside the JS heap by JS objects
  arrayBuffers: number  // the ArrayBuffer part of external
}`,
    returns: "A new object with the five numbers, read when it is called.",
    notes: [
      "`rss` is the process's resident memory as the OS counts it: the working set on Windows, the resident size of the task on macOS, and the resident pages in `/proc/self/statm` on Linux. It covers everything in the process: the JS heap, the renderer, decoded images, fonts and native libraries.",
      "`heapTotal` and `heapUsed` are the JS heap, `external` the memory JS objects hold outside it: the bytes of ArrayBuffers and of large strings. As in Node, `heapTotal` and `heapUsed` leave `external` out. `arrayBuffers` is the part of `external` held by ArrayBuffers and SharedArrayBuffers.",
      "The figures come from the same counts as [`gc.stats()`](/std/gc-stats/), which counts `extraMemory` in `heapSize` and `heapCapacity`.",
      "Reading it is cheap enough to poll and does not collect. `heapUsed` is what the last collection found alive, so it moves when the engine collects, not with each allocation.",
    ],
    examples: [
      {
        title: 'Show "memory used" in a settings page',
        lang: "ts",
        code: `import { runtime } from "skathi:runtime";
import { DataSize } from "skathi:units";

export function memoryText(): string {
  const { rss } = runtime.memoryUsage();
  return \`Memory used: \${DataSize.bytes(rss).format()}\`;
}`,
      },
    ],
    related: ["gc-stats", "gc", "runtime"],
    aliases: [
      "runtime.memoryUsage",
      "memoryUsage",
      "process.memoryUsage",
      "rss",
      "resident set size",
      "working set",
      "heapUsed",
      "heapTotal",
      "arrayBuffers",
      "memory used",
    ],
  },
  {
    slug: "gc",
    name: "gc",
    kind: "object",
    since: "0.11.0",
    summary:
      "The JS engine's garbage collector: collect now, read the heap's figures, and hear when the system runs low on memory.",
    declaration: ["gc"],
    notes: [
      "[`gc.collect()`](/std/gc-collect/) runs a collection now and, by default, hands the freed memory back to the OS. [`gc.stats()`](/std/gc-stats/) reads the heap's size and how many collections have run.",
      '`gc` is an `EventTarget`. Its `pressure` event fires when the OS says memory is running low. `event.level` is `"moderate"` or `"critical"`. `gc.onpressure` sets one handler, as `on` properties do on other event targets.',
      'Where the signal comes from: on Windows, the system\'s low-memory notification, which only has `"critical"`; on macOS, the memory pressure warning (`"moderate"`) and critical level (`"critical"`); on Linux, memory pressure stall information (PSI) in `/proc/pressure/memory`: some tasks stalled on memory for 150 ms in 2 s is `"moderate"`, all of them for 100 ms in 2 s is `"critical"`. A kernel without PSI, or one that refuses the watch to an unprivileged process, sends no events.',
      'A level is not sent again within 10 seconds, unless it rises from `"moderate"` to `"critical"`. While Windows stays low on memory, `"critical"` comes again every 10 seconds.',
      'On `"critical"`, the host itself runs a full collection and hands the freed memory back to the OS, as browsers do, after the listeners have run, so what they let go of is freed too. The app does not need to listen for that to happen.',
      "Events come on the app's event loop, in a hidden window too. A reload removes the page's listeners, its `onpressure` handler and the properties it put on `gc`.",
      "No permission is needed.",
    ],
    examples: [
      {
        title: "Drop caches when memory runs low",
        lang: "ts",
        code: `import { gc } from "skathi:runtime";

const thumbnails = new Map<string, ImageBitmap>();

gc.addEventListener("pressure", (event) => {
  for (const bitmap of thumbnails.values()) bitmap.close();
  thumbnails.clear();
  if (event.level === "moderate") gc.collect();
});`,
      },
      {
        title: "Log the heap every minute in a long-running app",
        lang: "ts",
        code: `import { gc } from "skathi:runtime";

setInterval(() => {
  const { heapSize, objects, collections } = gc.stats();
  console.info(\`heap \${(heapSize / 1_048_576).toFixed(1)} MB, \${objects} objects, \${collections.count} collections\`);
}, 60_000);`,
      },
    ],
    related: ["gc-collect", "gc-stats", "runtime-memory-usage"],
    aliases: [
      "garbage collector",
      "garbage collection",
      "GC",
      "GarbageCollector",
      "memory pressure",
      "low memory",
      "pressure event",
      "GcPressureEvent",
      "didReceiveMemoryWarning",
      "onTrimMemory",
      "DISPATCH_SOURCE_TYPE_MEMORYPRESSURE",
      "PSI",
    ],
  },
  {
    slug: "gc-collect",
    name: "gc.collect()",
    kind: "function",
    since: "0.11.0",
    summary: "Runs a garbage collection now and hands the freed memory back to the OS.",
    syntax: `${importLine("skathi:runtime", "gc")}

gc.collect(options?: CollectOptions): number

interface CollectOptions {
  mode?: "full" | "young"  // default "full"
  release?: boolean        // default true for "full"
  code?: boolean           // default false
}`,
    params: [
      {
        name: "options.mode",
        type: '"full" | "young"',
        description:
          '`"full"` collects the whole heap. `"young"` collects only the objects made since the last collection: quicker, and it frees less.',
        optional: true,
        default: '"full"',
      },
      {
        name: "options.release",
        type: "boolean",
        description:
          "Hands the freed pages back to the OS. The collection then runs twice, so that what the first one's finalizers let go of is freed too.",
        optional: true,
        default: 'true for "full"',
      },
      {
        name: "options.code",
        type: "boolean",
        description:
          "Also drops the compiled code of functions that are not running. Each compiles again the next time it is called.",
        optional: true,
        default: "false",
      },
    ],
    returns: "The milliseconds the collection took.",
    notes: [
      "The call is synchronous and blocks the JS thread for the time it returns: a few milliseconds for a small heap, more for a large one. Call it at a moment nobody waits on the app, such as after closing a document or when a window is hidden, not while it animates.",
      "The engine collects by itself as the app allocates, and the host runs a releasing collection when the app has been in the background for a while. `collect()` is for the moment the app knows it has just let go of a lot.",
      "Only what nothing refers to any more is freed. Drop the references first: clear the caches, the maps and the listeners that hold the objects.",
      "`code: true` frees more, and costs time later as functions compile again. The function that calls `collect()` is running, so the code is dropped when the current task ends, and the host collects again then; the milliseconds returned do not include that part.",
    ],
    examples: [
      {
        title: "Give the memory back after closing a document",
        lang: "ts",
        code: `import { gc } from "skathi:runtime";

export function closeDocument(tabs: Map<string, unknown>, id: string): void {
  tabs.delete(id);
  requestIdleCallback(() => {
    const ms = gc.collect();
    console.debug(\`collected in \${ms.toFixed(1)} ms\`);
  });
}`,
      },
      {
        title: "Check in a test that a view is released",
        lang: "ts",
        code: `import { gc } from "skathi:runtime";
import { sleep } from "skathi:time";

export async function isReleased(open: () => object, close: () => void): Promise<boolean> {
  const ref = new WeakRef(open());
  close();
  await sleep(0); // a WeakRef holds its object until the current task ends
  gc.collect({ release: false });
  return ref.deref() === undefined;
}`,
      },
    ],
    edgeCases: [
      '`mode: "young"` with `release: true` or `code: true` throws a `TypeError`: a young collection hands nothing back to the OS.',
      "`release: false` with `code: true` throws a `TypeError`: dropping code releases memory.",
      'A `mode` other than `"full"` or `"young"` throws a `TypeError`.',
    ],
    related: ["gc", "gc-stats", "runtime-memory-usage"],
    aliases: [
      "gc.collect",
      "collect garbage",
      "force GC",
      "global.gc",
      "Bun.gc",
      "release memory",
      "young collection",
      "eden",
      "full collection",
      "WeakRef",
      "FinalizationRegistry",
    ],
  },
  {
    slug: "gc-stats",
    name: "gc.stats()",
    kind: "function",
    since: "0.11.0",
    summary: "The JS heap's size, its object counts, and the collections that have run.",
    syntax: `${importLine("skathi:runtime", "gc")}

gc.stats(): HeapStats

interface HeapStats {
  heapSize: number          // bytes the last collection found alive, extraMemory included
  heapCapacity: number      // bytes the heap has reserved, extraMemory included
  extraMemory: number       // bytes held outside the heap by JS objects
  objects: number           // objects the last collection found alive
  protectedObjects: number  // objects the host keeps alive
  collections: {
    count: number
    totalMs: number
    lastMs: number
    young: { count: number; totalMs: number }
    full: { count: number; totalMs: number }
  }
}`,
    returns: "A new object, read when it is called. Reading is cheap enough to poll and does not collect.",
    notes: [
      "`extraMemory` is memory JS objects hold outside the heap: the bytes of ArrayBuffers and typed arrays, and of large strings. JavaScriptCore counts it in `heapSize` and `heapCapacity`, so a 64 MB `ArrayBuffer` adds 64 MB to all three.",
      "`heapSize` and `objects` are what the last collection found alive, so objects made since then count only from the next collection on, and it can be close to `extraMemory` before the first. To find a leak, compare the figures after [`gc.collect()`](/std/gc-collect/).",
      "`collections` counts every collection since the app started: the engine's own, the host's and those of `gc.collect()`. `young` are the collections of new objects only, `full` those of the whole heap. `lastMs` is the time the last one took, 0 before the first; `totalMs` adds them up.",
      "A collection's time runs from its start to its end. Some of it runs on the engine's own threads while JS goes on.",
      "`performance.memory` gives Chrome's three figures from the same counts, without `extraMemory`.",
    ],
    examples: [
      {
        title: "Measure what an operation leaves behind",
        lang: "ts",
        code: `import { gc } from "skathi:runtime";

export async function retained(operation: () => Promise<void>): Promise<number> {
  gc.collect({ release: false });
  const before = gc.stats().heapSize;
  await operation();
  gc.collect({ release: false });
  return gc.stats().heapSize - before;
}`,
      },
    ],
    related: ["gc", "gc-collect", "runtime-memory-usage"],
    aliases: [
      "gc.stats",
      "heap statistics",
      "heap size",
      "heapSize",
      "heapCapacity",
      "extraMemory",
      "object count",
      "collection count",
      "GC time",
      "bun:jsc heapStats",
      "v8.getHeapStatistics",
      "memory leak",
    ],
  },
]);
