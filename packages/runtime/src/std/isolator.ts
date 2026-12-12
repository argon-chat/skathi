export type IsolateLevel = "realm" | "vm" | "process";
export type ModuleSource = string | { source: string; url?: string };
export type HostFunction = (...args: never[]) => unknown;

export interface NetGrant {
  /** URLPattern strings for HTTP(S) requests, including redirect destinations. */
  fetch?: readonly string[];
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
  taskTime?: number;
}

export interface IsolateOptions {
  level: IsolateLevel;
  name?: string;
  modules?: readonly string[];
  expose?: Readonly<Record<string, Readonly<Record<string, HostFunction>>>>;
  net?: NetGrant;
  fs?: FsGrant;
  limits?: IsolateLimits;
  resolve?: (specifier: string, referrer: string) => ModuleSource | null | Promise<ModuleSource | null>;
  /** Max only. The helper runs with JIT disabled by default. */
  jit?: boolean;
  wasm?: boolean;
}

export interface IsolateSupport {
  available: boolean;
  reason?: string;
  jit: boolean;
  wasm: boolean;
  memoryLimit: "hard" | "polled" | "soft" | "none";
  taskTime: boolean;
}

export interface IsolateExit {
  reason: "closed" | "terminated" | "timeout" | "memory" | "crashed";
  /** Helper exit status at Max. A Unix signal is reported as its negative number. */
  exitCode?: number;
}

export interface IsolateMemory {
  heapSize: number;
  heapCapacity: number;
  external: number;
  /** Most recent helper process memory sample, in bytes. */
  process?: number;
}

declare class NativeIsolate extends EventTarget {
  private constructor();
  readonly id: number;
  readonly name: string;
  readonly level: IsolateLevel;
  readonly state: "running" | "closed";
  readonly exited: Promise<IsolateExit>;
  define(specifier: string, source: ModuleSource): void;
  import(specifier: string): Promise<IsolateModule>;
  evaluate(source: string, options?: { url?: string }): Promise<unknown>;
  postMessage(message: unknown, transfer?: readonly ArrayBuffer[]): void;
  onmessage: ((event: MessageEvent) => void) | null;
  onmessageerror: ((event: MessageEvent) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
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
  readonly code: IsolateExit["reason"] | "unsupported" | "denied" | "module";
  readonly isolateId: number;
  readonly isolateName: string;
}

export type Isolate = NativeIsolate;
export type IsolateModule = NativeModule;

declare const __sk_std: {
  isolator: {
    Isolate: typeof NativeIsolate;
    IsolateModule: typeof NativeModule;
    IsolateError: { new (message?: string): IsolateError };
    IsolateLevel: {
      readonly Low: "realm";
      readonly Moderate: "vm";
      readonly Max: "process";
    };
    isolator: {
      create(options: IsolateOptions): Promise<Isolate>;
      supports(level: IsolateLevel): IsolateSupport;
      list(): readonly Isolate[];
    };
  };
};

export const Isolate = __sk_std.isolator.Isolate;
export const IsolateModule = __sk_std.isolator.IsolateModule;
export const IsolateError = __sk_std.isolator.IsolateError;
export const IsolateLevel = __sk_std.isolator.IsolateLevel;
export const isolator = __sk_std.isolator.isolator;
