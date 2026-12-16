import type { TimeSpan } from "./time";

export type AwakeLevel = "system" | "display";

export interface AwakeOptions {
  /** What the app is doing, shown in the system's power tools. At most 200 characters. */
  reason: string;
  /** The default, "system", allows the display to sleep. "display" keeps it on too. */
  level?: AwakeLevel;
  /** Milliseconds or a duration until release, including time asleep. */
  timeout?: number | TimeSpan;
  /** Aborting releases the hold. An already aborted signal rejects the call. */
  signal?: AbortSignal;
}

export type AwakeReleaseCause = "release" | "timeout" | "abort";

export interface AwakeReleaseEvent extends Event {
  readonly cause: AwakeReleaseCause;
}

export interface AwakeHold extends EventTarget {
  readonly reason: string;
  readonly level: AwakeLevel;
  readonly released: boolean;
  release(): void;
  [Symbol.dispose](): void;
  onrelease: ((event: AwakeReleaseEvent) => void) | null;
}

export interface Power {
  /** Resolves when the system accepts the request. Release the hold when work ends. */
  keepAwake(options: AwakeOptions): Promise<AwakeHold>;
  /** Releases before the task's result reaches the caller. A refused request still runs the task. */
  keepAwake<T>(options: AwakeOptions, task: (hold: AwakeHold) => T | PromiseLike<T>): Promise<T>;
}

declare const __sk_std: { power: { power: Power } };

export const power: Power = __sk_std.power.power;
