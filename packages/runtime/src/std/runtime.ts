// `skathi:runtime`: the Skathi this app runs on, how the app reached it, and its JS heap. The host
// installs the objects.

/** The set of APIs the host was built for. */
export type Edition = "desktop" | "iot" | "mobile";

/** A part a host can be built without, or how its engine was built. */
export type Feature =
  | "audio"
  | "spatial-audio"
  | "storages"
  | "clipboard"
  | "indexeddb"
  | "webgpu"
  | "lottie"
  | "video"
  | "hotkeys"
  | "gamepad"
  | "webview"
  | "battery"
  | "ffi"
  | "fs"
  | "sqlite"
  | "process"
  | "serial"
  | "hid"
  | "usb"
  | "sockets"
  | "tray"
  | "notifications"
  | "dialogs"
  | "share"
  | "webauthn"
  | "media-session"
  | "capture"
  | "network"
  | "badge"
  | "power"
  | "accessibility"
  | "xdg-portal"
  | "keyring"
  | "devtools"
  | "native-aot"
  | "no-jit"
  | "no-wasm";

/** Bytes, in the shape of Node's `process.memoryUsage()`. */
export interface MemoryUsage {
  /** The process's resident memory, as the OS counts it. */
  rss: number;
  /** The JS heap without `external`, as Node counts it. */
  heapTotal: number;
  heapUsed: number;
  /** Held outside the JS heap by JS objects: ArrayBuffers, big strings. */
  external: number;
  /** The part of `external` that is ArrayBuffer and SharedArrayBuffer bytes. */
  arrayBuffers: number;
}

export interface Runtime {
  /** The Skathi version of the host, not the app's own (`app.getVersion()`). */
  readonly version: string;
  readonly edition: Edition;
  /** The optional parts this host was built with. */
  readonly features: ReadonlySet<Feature>;
  memoryUsage(): MemoryUsage;
}

export interface CollectOptions {
  /** `"young"` collects only what was allocated since the last collection. */
  mode?: "full" | "young";
  /** Hands the freed pages back to the OS; the default for `"full"`, not allowed with `"young"`. */
  release?: boolean;
  /** Also drops compiled code that is not running. */
  code?: boolean;
}

export interface HeapStats {
  /** Bytes of the objects the last collection found alive, `extraMemory` included. */
  heapSize: number;
  /** Bytes the heap has reserved, `extraMemory` included. */
  heapCapacity: number;
  /** Bytes held outside the heap by JS objects: ArrayBuffers, big strings. */
  extraMemory: number;
  /** Objects the last collection found alive. */
  objects: number;
  /** Objects the host keeps alive. */
  protectedObjects: number;
  /** Since the app started, the engine's own collections included. */
  collections: {
    count: number;
    totalMs: number;
    /** 0 before the first. */
    lastMs: number;
    young: { count: number; totalMs: number };
    full: { count: number; totalMs: number };
  };
}

export interface GcPressureEvent extends Event {
  readonly level: "moderate" | "critical";
}

interface GarbageCollectorEvents {
  pressure: GcPressureEvent;
}

/** The JS engine's collector. `pressure` fires when the OS runs low on memory. */
export interface GarbageCollector extends EventTarget {
  /** Collects now, blocking the JS thread. Returns the milliseconds taken. */
  collect(options?: CollectOptions): number;
  stats(): HeapStats;
  onpressure: ((event: GcPressureEvent) => void) | null;
  addEventListener<K extends keyof GarbageCollectorEvents>(
    type: K,
    listener: (event: GarbageCollectorEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof GarbageCollectorEvents>(
    type: K,
    listener: (event: GarbageCollectorEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

interface RuntimeStatics {
  readonly prototype: Runtime;
  /** The app's code is running from its native image. False after a reload, which runs the bundle. */
  isAot(): boolean;
  /** The app needs no file beside its executable. */
  isSingleFile(): boolean;
}

declare const __sk_std: { Runtime: RuntimeStatics; runtime: Runtime; gc: GarbageCollector };

export const Runtime: RuntimeStatics = __sk_std.Runtime;
export const runtime: Runtime = __sk_std.runtime;
export const gc: GarbageCollector = __sk_std.gc;
