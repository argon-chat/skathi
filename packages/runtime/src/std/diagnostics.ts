// `skathi:diagnostics`: what an error reporter needs from the host, with no vendor in it. The host
// installs `diagnostics`.

import type { Edition } from "./runtime";

export interface DiagnosticsContext {
  os: {
    /** `"Windows"`, `"macOS"`, or the Linux distribution's name (`"Linux"` without one). */
    name: string;
    /** `"10.0.26100"`, `"15.1"`, the distribution's version. */
    version: string;
    /** The kernel's release, on Linux. */
    kernelVersion?: string;
  };
  device: {
    /** The machine's, an x64 host under emulation included: `"x64"` or `"arm64"`. */
    arch: string;
    cpu?: string;
    cores: number;
    /** Bytes of physical memory. */
    memory?: number;
    /** The primary window's display, in CSS pixels, and its scale. */
    screen?: { width: number; height: number; scale: number };
  };
  /** The adapter the primary window renders with, where the renderer names it. */
  gpu?: { name: string; vendor?: string; driver?: string; software: boolean };
  app: {
    name: string;
    version: string;
    /** When the process started, in milliseconds since the epoch. */
    startTime: number;
    /** The SHA-256 of the app's package, in hex; absent when no package was loaded (`sk dev`). */
    build?: string;
  };
  runtime: {
    /** The Skathi version of the host. */
    version: string;
    edition: Edition;
    /** `"aot"` while the app's code runs from its native image; a reload runs the bundle under the JIT. */
    engine: "jit" | "aot";
  };
  culture: { locale: string; timeZone: string };
}

export interface OutboxEntry {
  url: string;
  headers?: Record<string, string>;
  body: string | ArrayBuffer | ArrayBufferView;
  /** What `hold()` holds it by. Letters, digits, `-` and `_`, at most 32. */
  category: string;
  /**
   * When the body's first line is a JSON object with `sent_at`, the host sets it to the time of each
   * send, as an RFC 3339 UTC string.
   */
  rewriteSentAt?: boolean;
}

export interface Outbox {
  /**
   * Writes the entry to disk; a host thread sends it, oldest first, until the server answers it. False
   * when diagnostics are off or the user said no; nothing is written then.
   */
  enqueue(entry: OutboxEntry): boolean;
  /** Sends nothing of `category` until `until`, in milliseconds since the epoch. */
  hold(category: string, until: number): void;
  /** Resolves true when nothing is sendable now (backoff and holds aside), or false after `timeout` ms (default 2000). */
  flush(timeout?: number): Promise<boolean>;
}

export interface ConsoleHostEvent {
  type: "console";
  /** Milliseconds since the epoch. */
  timestamp: number;
  level: "log" | "info" | "warn" | "error" | "debug" | "trace";
  /** The line as the console printed it, the user's home folder in it as `~`. */
  message: string;
}

export interface HttpHostEvent {
  type: "http";
  timestamp: number;
  api: "fetch" | "xhr";
  method: string;
  /** Without the query, the fragment or a `user:password@`. */
  url: string;
  /** 0 when the request failed without a response. */
  status: number;
  /** Milliseconds from the request to its outcome. */
  duration: number;
}

export interface LifecycleHostEvent {
  type: "app.lifecycle";
  timestamp: number;
  action: "open" | "close" | "focus" | "blur" | "minimize" | "restore";
  /** `"main"` for the primary window, else the pop-out's id; only pop-outs report `close`. */
  window: string;
}

/** What the server answered to an entry; one per send. */
export interface OutboxHostEvent {
  type: "outbox";
  timestamp: number;
  category: string;
  /** 0 when the request failed without a response. */
  status: number;
  /** Lower-case names. */
  headers: Record<string, string>;
}

export type HostEvent = ConsoleHostEvent | HttpHostEvent | LifecycleHostEvent | OutboxHostEvent;

export interface Session {
  /** A random UUID, new each launch. */
  id: string;
  /** Milliseconds since the epoch. */
  started: number;
  /** What the app last passed to `updateSession()`; `null` before. */
  data: unknown;
}

export interface PreviousSession extends Session {
  /** `"exited"` when the run closed cleanly, `"abnormal"` when it ended any other way. */
  status: "exited" | "abnormal";
  /** When it closed; `null` for an abnormal end. */
  ended: number | null;
}

/**
 * Lines `firstLine` to `lastLine` of the script the engine calls `url` are `target`'s, moved down by
 * `lineOffset`: a frame at `url:line:column` in that range is `target:(line - lineOffset):column`.
 */
export interface SourceSection {
  url: string;
  firstLine: number;
  lastLine: number;
  target: string;
  lineOffset: number;
}

export interface Diagnostics {
  /**
   * False in `sk dev` and debug hosts, unless `SK_DIAGNOSTICS=1` is set. Off, the outbox takes
   * nothing and host events still arrive.
   */
  readonly enabled: boolean;
  /** The user's answer, kept across launches; true until `setConsent(false)`. */
  readonly consent: boolean;
  /** False drops what the outbox holds and takes nothing more until true. */
  setConsent(consent: boolean): void;
  /** `{ "sk://app.prod.js": "<uuid>" }`, the IDs `sk publish` writes into `symbols/`; empty without a package. */
  debugIds(): Record<string, string>;
  /**
   * While the app's code runs from its native image, its frames name the image's input script; this
   * says where those lines are in `sk://app.prod.js`. Empty under the JIT.
   */
  sourceSections(): SourceSection[];
  context(): DiagnosticsContext;
  /**
   * This launch's session, and the last run that is over (an abnormal one first); a run still open
   * in another instance is never `previous`. Each run is `previous` once; `null` when there is none.
   */
  session(): { current: Session; previous: PreviousSession | null };
  /** Keeps `data` (JSON) with this launch's session, for the next launch to read. */
  updateSession(data: unknown): void;
  /** Calls `listener` with each host event, in order, from the next turn on; returns the unsubscribe. */
  onHostEvent(listener: (event: HostEvent) => void): () => void;
  readonly outbox: Outbox;
}

declare const __sk_std: { diagnostics: Diagnostics };

export const diagnostics: Diagnostics = __sk_std.diagnostics;
