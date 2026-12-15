export type IsolateLevel = "realm" | "vm" | "process";
export type ModuleSource = string | { source: string; url?: string };
export type HostFunction = (...args: never[]) => unknown;

export type QuotaGrant = true | { quota: number };

export interface StorageGrant {
  /** Partition storage. Defaults to 5 MiB, up to 16 MiB and 16,384 entries. */
  local?: QuotaGrant;
  /** Per-isolate storage. Defaults to 5 MiB, up to 16 MiB and 16,384 entries. */
  session?: QuotaGrant;
  indexedDB?: QuotaGrant;
}

export interface NetGrant {
  /** URLPattern strings for HTTP(S) requests, including redirect destinations. */
  fetch?: readonly string[];
  /** SHA-256 leaf certificate fingerprints for granted HTTPS and WSS origins. */
  pins?: Readonly<Record<string, string | readonly string[]>>;
  cache?: QuotaGrant;
  /** A private jar for granted fetch and WebSocket requests. Defaults to "none". */
  cookies?: "none" | "own";
  /** URLPattern strings for WebSocket connections. */
  websocket?: readonly string[];
  /** Host and port rules within the app's TCP permissions. */
  tcp?: readonly string[];
}

export interface FsGrant {
  /** Files or directory trees the isolate may read. */
  read?: readonly string[];
  /** Files or directory trees the isolate may modify, and read. */
  write?: readonly string[];
}

export interface IsolateLimits {
  /** Bytes of VM heap at Moderate, or total helper process memory at Max. */
  memory?: number;
  /** Milliseconds to wait for a process helper to start. Defaults to two minutes. */
  startTime?: number;
  taskTime?: number;
  /** Bytes the granted pools may map together. Defaults to 128 MiB, up to 1 GiB. */
  shared?: number;
}

export interface IsolateOptions {
  level: IsolateLevel;
  name?: string;
  modules?: readonly string[];
  expose?: Readonly<Record<string, Readonly<Record<string, HostFunction>>>>;
  net?: NetGrant;
  storage?: StorageGrant;
  /** Select a named partition. Access to its cookies requires net.cookies "own". */
  partition?: string;
  fs?: FsGrant;
  limits?: IsolateLimits;
  resolve?: (specifier: string, referrer: string) => ModuleSource | null | Promise<ModuleSource | null>;
  /** Max only. The helper runs with JIT disabled by default. */
  jit?: boolean;
  /** Max only. Enabled when the host provides WebAssembly. */
  wasm?: boolean;
  /** Pools the isolate imports as `shared:<name>`. A pool is granted to one isolate, once. */
  shared?: Readonly<Record<string, SharedPool>>;
}

export interface IsolateCookie {
  name: string;
  value: string;
  domain: string;
  path: string;
  hostOnly: boolean;
  secure: boolean;
  httpOnly: boolean;
  sameSite: "" | "Strict" | "Lax" | "None";
  /** Unix milliseconds, or null for a session cookie. */
  expires: number | null;
}

export interface IsolateCookieInit extends Partial<Omit<IsolateCookie, "hostOnly">> {
  url: string;
  name: string;
  value: string;
}

export interface IsolateCookies {
  get(url: string, name: string): IsolateCookie | null;
  getAll(url: string): IsolateCookie[];
  set(cookie: IsolateCookieInit): void;
  delete(url: string, name: string): number;
  clear(): void;
}

/** Bytes on disk for each kind of partition data. */
export interface PartitionUsage {
  cookies: number;
  local: number;
  indexedDB: number;
  cache: number;
}

export type PartitionKind = keyof PartitionUsage;

export interface IsolateLocal {
  get(key: string): Promise<string | null>;
  set(key: string, value: string): Promise<void>;
  delete(key: string): Promise<boolean>;
  keys(): Promise<string[]>;
  clear(): Promise<void>;
}

export interface IsolatePartition {
  readonly local: IsolateLocal;
  readonly cookies: IsolateCookies;
  usage(): Promise<PartitionUsage>;
  /** Omit kinds to clear everything, including data in live isolates. */
  clear(kinds?: readonly PartitionKind[]): Promise<void>;
  /** Rejects while any isolate holds this partition. */
  delete(): Promise<void>;
}

export interface IsolateSupport {
  available: boolean;
  reason?: string;
  jit: boolean;
  wasm: boolean;
  memoryLimit: "hard" | "polled" | "soft" | "none";
  taskTime: boolean;
  /** The level can be granted SharedPool objects. */
  shared: boolean;
}

export interface IsolateExit {
  reason: "closed" | "terminated" | "timeout" | "memory" | "crashed";
  /** The VM thread still held its slot and partition when the exit was reported. */
  lingering?: boolean;
  /** Helper exit status at Max. A Unix signal is reported as its negative number. */
  exitCode?: number;
  /** Present when the host could not persist the last partition writes. */
  storageError?: string;
}

export interface IsolateMemory {
  heapSize: number;
  heapCapacity: number;
  external: number;
  /** Most recent helper process memory sample, in bytes. */
  process?: number;
  /** Bytes the pools granted to the isolate map. */
  shared: number;
}

export type IsolateNetworkEvent = Event &
  (
    | {
        readonly kind: "address-refused";
        readonly host: string;
        readonly address: string;
        readonly port: number;
      }
    | { readonly kind: "certificate-refused"; readonly origin: string; readonly fingerprint: string }
    | { readonly kind: "reports-dropped"; readonly count: number }
  );

declare class NativeIsolate extends EventTarget {
  private constructor();
  readonly id: number;
  readonly name: string;
  readonly level: IsolateLevel;
  readonly state: "running" | "lingering" | "closed";
  readonly exited: Promise<IsolateExit>;
  define(specifier: string, source: ModuleSource): void;
  import(specifier: string): Promise<IsolateModule>;
  evaluate(source: string, options?: { url?: string }): Promise<unknown>;
  postMessage(message: unknown, transfer?: readonly ArrayBuffer[]): void;
  onmessage: ((event: MessageEvent) => void) | null;
  onmessageerror: ((event: MessageEvent) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  onnetwork: ((event: IsolateNetworkEvent) => void) | null;
  memory(): Promise<IsolateMemory>;
  terminate(): Promise<IsolateExit>;
  [Symbol.asyncDispose](): Promise<void>;
}

declare class NativeModule {
  private constructor();
  readonly specifier: string;
  /** String export names in ECMAScript module namespace order, including re-exports. */
  readonly exports: readonly string[];
  call(name: string, ...args: unknown[]): Promise<unknown>;
  get(name: string): Promise<unknown>;
}

export interface IsolateError extends Error {
  readonly code: IsolateExit["reason"] | "unsupported" | "denied" | "module" | "busy";
  readonly isolateId: number;
  readonly isolateName: string;
}

export interface SharedPoolOptions {
  slots: number;
  /** Rounded up to the page size. */
  slotSize: number;
}

export interface SlotWaitOptions {
  signal?: AbortSignal;
}

declare class NativeSlot {
  private constructor();
  /** The slot's position in its pool, the same for every lease. */
  readonly index: number;
  /** slotSize bytes over the slot, new for each lease; empty after send() or release(). */
  readonly bytes: ArrayBuffer;
  /** The length the sender passed, or slotSize for an acquired slot. */
  readonly byteLength: number;
  /** The tag the sender passed, or 0 for an acquired slot. */
  readonly tag: number;
  /** Gives the slot to the other side. byteLength defaults to slotSize and tag to 0. */
  send(byteLength?: number, tag?: number): void;
  /** Returns the slot to the free list. */
  release(): void;
}

declare class NativeSharedPool {
  constructor(options: SharedPoolOptions);
  readonly slots: number;
  readonly slotSize: number;
  /** A free slot, in arrival order with the other side's waiters. */
  acquire(options?: SlotWaitOptions): Promise<NativeSlot>;
  /** The next slot the other side sent, in send order. */
  receive(options?: SlotWaitOptions): Promise<NativeSlot>;
  /** Ends the pool on both sides. Slots the app holds keep their bytes until released. */
  close(): void;
  [Symbol.asyncIterator](): AsyncIterator<NativeSlot, undefined>;
}

export type SharedPool = NativeSharedPool;
export type Slot = NativeSlot;
/** An isolate's end of a pool: the default export of `shared:<name>`. */
export type GrantedPool = Omit<NativeSharedPool, "close">;
export type Isolate = NativeIsolate;
export type IsolateModule = NativeModule;

declare const __sk_std: {
  isolator: {
    Isolate: typeof NativeIsolate;
    SharedPool: typeof NativeSharedPool;
    Slot: typeof NativeSlot;
    IsolateModule: typeof NativeModule;
    IsolateError: { new (message?: string): IsolateError };
    IsolateLevel: {
      readonly Low: "realm";
      readonly Moderate: "vm";
      readonly Max: "process";
    };
    isolator: {
      create(options: IsolateOptions): Promise<Isolate>;
      partition(id: string): IsolatePartition;
      /** IDs of partitions with data on disk. */
      partitions(): Promise<string[]>;
      supports(level: IsolateLevel): IsolateSupport;
      list(): readonly Isolate[];
    };
  };
};

export const Isolate = __sk_std.isolator.Isolate;
export const SharedPool = __sk_std.isolator.SharedPool;
export const Slot = __sk_std.isolator.Slot;
export const IsolateModule = __sk_std.isolator.IsolateModule;
export const IsolateError = __sk_std.isolator.IsolateError;
export const IsolateLevel = __sk_std.isolator.IsolateLevel;
export const isolator = __sk_std.isolator.isolator;
