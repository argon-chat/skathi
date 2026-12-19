import { reportException } from "./report-exception";
import type { MirrorElement, MirrorNode, MirrorRect } from "./types";
import { rectOf } from "./dom-members";
import { branded } from "./collections";
import { nativeEventClass } from "./forms";
import { asDomRect } from "./computed-style";

// ResizeObserver / IntersectionObserver run after layout and before paint (HTML "update the rendering"): a callback
// sees the size the frame is about to paint, and what it changes paints in that frame. The host runs one step per
// frame through `__sk_set_layout_hook`: it calls `layoutStep` once per op, drains microtasks after each call, and lays
// out again between rounds when callbacks changed anything.
// It has to be real: @floating-ui's `autoUpdate` waits for a ResizeObserver report before placing an element, so an
// inert observer leaves every popover at its pre-layout 0×0 position.
interface ResizeEntryLike {
  target: MirrorElement;
  contentRect: MirrorRect;
  borderBoxSize: readonly { inlineSize: number; blockSize: number }[];
  contentBoxSize: readonly { inlineSize: number; blockSize: number }[];
  devicePixelContentBoxSize: readonly { inlineSize: number; blockSize: number }[];
}
type Box = "content-box" | "border-box" | "device-pixel-content-box";
interface Observation {
  box: Box;
  last?: readonly number[];
}

function measure(target: MirrorElement): readonly number[] {
  const scale = Number((globalThis as { devicePixelRatio?: number }).devicePixelRatio) || 1;
  if (typeof __sk_resize_box === "function") return __sk_resize_box(target.__skId, scale);
  const { width: w, height: h } = rectOf(target);
  return [0, 0, w, h, w, h, Math.round(w * scale), Math.round(h * scale)];
}

export interface ResizeObserverLike {
  _callback: (this: ResizeObserverLike, entries: ResizeEntryLike[], ob: ResizeObserverLike) => void;
  _targets: Map<MirrorElement, Observation>;
  _active: [MirrorElement, Observation, readonly number[], number][];
  _skipped: boolean;
}

export const resizeObservers: ResizeObserverLike[] = [];
export const resizeDue: ResizeObserverLike[] = [];
export let resizeDepth = Infinity;

/** Nodes from `node` to its tree's root, itself included: a root or detached node is 1, so the first gather (depth 0) takes every target. */
function nodeDepth(node: MirrorNode): number {
  let d = 1;
  for (let n = node.parentNode; n; n = n.parentNode) d++;
  return d;
}

export function gatherResizes(depth: number): number {
  resizeDue.length = 0;
  resizeDepth = Infinity;
  for (const ob of resizeObservers) {
    ob._active = [];
    ob._skipped = false;
    for (const [target, observation] of ob._targets) {
      const { box, last } = observation;
      const r = measure(target);
      const i = box === "content-box" ? 2 : box === "border-box" ? 4 : 6;
      if (last && last[i] === r[i] && last[i + 1] === r[i + 1]) continue;
      const d = nodeDepth(target);
      if (d > depth) ob._active.push([target, observation, r, d]);
      else ob._skipped = true;
    }
    if (ob._active.length) resizeDue.push(ob);
  }
  return resizeDue.length;
}

export function broadcastNextResize(): number {
  const ob = resizeDue.shift();
  if (ob && ob._active.length) {
    const entries: ResizeEntryLike[] = [];
    for (const [target, observation, size, d] of ob._active) {
      entries.push(resizeEntry(target, size));
      observation.last = size;
      if (d < resizeDepth) resizeDepth = d;
    }
    ob._active = [];
    try {
      ob._callback.call(ob, entries, ob);
    } catch (e) {
      reportException(e);
    }
  }
  return resizeDue.length;
}

function resizeEntry(target: MirrorElement, size: readonly number[]): ResizeEntryLike {
  const [x = 0, y = 0, width = 0, height = 0] = size;
  const box = (index: number) =>
    Object.freeze([
      Object.freeze(branded("ResizeObserverSize", { inlineSize: size[index]!, blockSize: size[index + 1]! })),
    ]);
  const contentRect = asDomRect({
    x,
    y,
    width,
    height,
    top: y,
    left: x,
    right: x + width,
    bottom: y + height,
    toJSON() {
      return this;
    },
  });
  return branded("ResizeObserverEntry", {
    target,
    contentRect,
    borderBoxSize: box(4),
    contentBoxSize: box(2),
    devicePixelContentBoxSize: box(6),
  });
}

const RESIZE_LOOP_MESSAGE = "ResizeObserver loop completed with undelivered notifications.";

/**
 * Reports the resize loop error at the global: a cancelable `ErrorEvent`, and `window.onerror` called the HTML way
 * `(message, source, lineno, colno, error)`. The engine would hand `onerror` the event alone (breaking Sentry's
 * filter), so the attribute is held back from dispatch and called here.
 */
export function deliverResizeLoopError(): void {
  const g = globalThis as unknown as {
    onerror?: unknown;
    dispatchEvent?: (e: Event) => boolean;
  };
  if (!ErrorEventClass) return;
  const ev = new ErrorEventClass("error", {
    cancelable: true,
    message: RESIZE_LOOP_MESSAGE,
    filename: "",
    lineno: 0,
    colno: 0,
    error: null,
  });
  const handler = g.onerror;
  const own = Object.getOwnPropertyDescriptor(g, "onerror");
  let hidden = false;
  if (typeof handler === "function" && own?.writable) {
    try {
      g.onerror = null;
      hidden = true;
    } catch {
      /* not writable after all: the engine calls it as an attribute */
    }
  }
  try {
    g.dispatchEvent?.(ev);
  } finally {
    if (hidden) g.onerror = handler;
  }
  if (hidden) {
    try {
      (handler as (...a: unknown[]) => unknown).call(globalThis, RESIZE_LOOP_MESSAGE, "", 0, 0, null);
    } catch (e) {
      (globalThis.queueMicrotask ?? queueMicrotask)(() => {
        throw e;
      });
    }
  }
}

type ErrorEventInit = {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  message?: string;
  filename?: string;
  lineno?: number;
  colno?: number;
  error?: unknown;
};
const ErrorEventClass = nativeEventClass<ErrorEventInit>("ErrorEvent");
