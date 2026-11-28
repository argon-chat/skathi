import type { MirrorNode } from "./types";
import { TOUCH_HANDLERS, mods, propagate, touchCapable } from "./events";
import { mark, vacant } from "./realm";
import { handlers, nodeById } from "./nodes";
import { globalHandlers } from "./listeners";
import { appRoot } from "./root";
import { noteActivation } from "./activation";
import { theGlobal } from "./interfaces";
import { releaseTouch, touchTargets } from "./pointer-capture";

// Lockstep with sk-tree's touch.rs: [count, then per touch flags, identifier, target node, clientX, clientY,
// screenX, screenY, radiusX, radiusY, rotationAngle, force].
const STRIDE = 11;
const LISTED = 1;
const CHANGED = 2;

interface ListenerTarget {
  addEventListener?(type: string, fn: (ev: Event) => void): void;
  removeEventListener?(type: string, fn: (ev: Event) => void): void;
}

if (touchCapable()) {
  for (const host of [globalThis, globalThis.document] as (ListenerTarget | undefined)[]) {
    for (const type of TOUCH_HANDLERS) {
      const prop = `on${type}`;
      if (!host || !vacant(host, prop)) continue;
      let slot: { fn: unknown; listener: (ev: Event) => void } | null = null;
      Object.defineProperty(host, prop, {
        get: mark(() => slot?.fn ?? null),
        set: mark((v: unknown) => {
          const fn = v !== null && (typeof v === "function" || typeof v === "object") ? v : null;
          if (slot && !fn) {
            host.removeEventListener?.(type, slot.listener);
            slot = null;
          } else if (slot) slot.fn = fn;
          else if (fn) {
            const entry = {
              fn,
              listener: (ev: Event) => {
                if (typeof entry.fn !== "function") return;
                if ((entry.fn as (this: unknown, ev: Event) => unknown).call(host, ev) === false) ev.preventDefault();
              },
            };
            slot = entry;
            host.addEventListener?.(type, entry.listener);
          }
        }),
        configurable: true,
      });
    }
  }
}

type TouchCtor = new (init: Record<string, unknown>) => object;
type TouchEventCtor = new (type: string, init: Record<string, unknown>) => Event;

/** Is a listener on `target`'s path for `name` able to cancel it: one that is not passive. */
function blockingListener(path: readonly object[], name: string): boolean {
  for (const n of path) {
    const b = (handlers.get(n as MirrorNode) ?? globalHandlers.get(n))?.[name];
    if (!b) continue;
    if ((b.bubble && !b.passiveB) || (b.capture && !b.passiveC)) return true;
    if (b.extraB.some((e) => !e.removed && !e.passive) || b.extraC.some((e) => !e.removed && !e.passive)) return true;
  }
  return false;
}

/**
 * A touch contact's TouchEvent, at the element it started on even once that left the tree. `cancelable` is the host's
 * say (a touch the host is scrolling cannot cancel its moves) and needs a listener that is not passive, as Chromium has it.
 */
export function dispatchTouch(name: string, hostCancelable: number, d: number, raw: unknown): boolean {
  if (!Array.isArray(raw)) return true;
  const n = raw as number[];
  const Touch = theGlobal("Touch") as TouchCtor | undefined;
  const TouchEvent = theGlobal("TouchEvent") as TouchEventCtor | undefined;
  if (typeof Touch !== "function" || typeof TouchEvent !== "function") return true;
  const count = n[0] ?? 0;
  const listed: object[] = [];
  const changed: object[] = [];
  const targets = new Map<object, MirrorNode>();
  const ended: number[] = [];
  let target: MirrorNode | undefined;
  for (let i = 0; i < count; i++) {
    const at = 1 + i * STRIDE;
    const flags = n[at]!;
    const identifier = n[at + 1]!;
    if (name === "touchstart" && flags & CHANGED) {
      const started = nodeById(n[at + 2] as SkNodeId);
      if (started) touchTargets.set(identifier, started);
    }
    // Not the host's node id after the start: by then it may name another element.
    const el = touchTargets.get(identifier);
    if (!el) continue;
    const touch = new Touch({
      identifier,
      target: el,
      clientX: n[at + 3]!,
      clientY: n[at + 4]!,
      pageX: n[at + 3]!,
      pageY: n[at + 4]!,
      screenX: n[at + 5]!,
      screenY: n[at + 6]!,
      radiusX: n[at + 7]!,
      radiusY: n[at + 8]!,
      rotationAngle: n[at + 9]!,
      force: n[at + 10]!,
    });
    targets.set(touch, el);
    if (flags & LISTED) listed.push(touch);
    if (flags & CHANGED) {
      changed.push(touch);
      target ??= el;
    }
    if (flags & CHANGED && !(flags & LISTED)) ended.push(identifier);
  }
  try {
    return target ? fire(TouchEvent, name, target, hostCancelable, d, listed, changed, targets) : true;
  } finally {
    for (const id of ended) releaseTouch(id, (node) => handlers.delete(node));
  }
}

function fire(
  TouchEvent: TouchEventCtor,
  name: string,
  target: MirrorNode,
  hostCancelable: number,
  d: number,
  listed: object[],
  changed: object[],
  targets: Map<object, MirrorNode>,
): boolean {
  const path: object[] = [];
  let top: MirrorNode = target;
  for (let p: MirrorNode | null = target; p; p = p.parentNode) {
    path.push(p);
    top = p;
  }
  const connected = top === appRoot;
  if (connected && globalHandlers.size) {
    if (globalThis.document) path.push(globalThis.document);
    path.push(globalThis);
  }
  if (!path.some((p) => (handlers.get(p as MirrorNode) ?? globalHandlers.get(p))?.[name])) return true;
  if (name === "touchend") {
    globalThis.__skStickyActivation?.();
    noteActivation(name, undefined);
  }
  const ev = new TouchEvent(name, {
    bubbles: true,
    cancelable: name !== "touchcancel" && !!hostCancelable && blockingListener(path, name),
    composed: true,
    touches: listed,
    targetTouches: listed.filter((t) => targets.get(t) === target),
    changedTouches: changed,
    ...mods(d),
  });
  return propagate(target, name, ev, !connected);
}
