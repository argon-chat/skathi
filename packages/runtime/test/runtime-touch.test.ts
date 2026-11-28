// Touch contacts drive the host's mouse codes with a touch packet (sk-tree's touch.rs): each contact is a pointer of its
// own, only the primary one fires mouse events, and each is captured implicitly to where it went down.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { createRuntime, type MirrorElement } from "./runtime-harness";

class FakePointerEvent extends Event {
  constructor(type: string, init: Record<string, unknown> = {}) {
    super(type, init as EventInit);
    for (const k of Object.keys(init))
      if (k !== "coalescedEvents" && k !== "predictedEvents" && k !== "bubbles" && k !== "cancelable")
        Object.defineProperty(this, k, { value: init[k], configurable: true });
  }
}
class FakeMouseEvent extends FakePointerEvent {}

const real = Object.getOwnPropertyDescriptor(globalThis, "PointerEvent");
beforeAll(() => Object.defineProperty(globalThis, "PointerEvent", { value: FakePointerEvent, configurable: true }));
afterAll(() => {
  if (real) Object.defineProperty(globalThis, "PointerEvent", real);
  else delete (globalThis as { PointerEvent?: unknown }).PointerEvent;
});

type Ev = Event & {
  pointerId: number;
  pointerType: string;
  isPrimary: boolean;
  buttons: number;
  pressure: number;
  width: number;
  height: number;
};
type Rt = ReturnType<typeof createRuntime>;

const world = () => {
  const rt = createRuntime({ MouseEvent: FakeMouseEvent });
  const root = rt.nodeOps.createElement("root");
  const a = rt.nodeOps.createElement("div");
  const b = rt.nodeOps.createElement("div");
  rt.nodeOps.insert(a, root, null);
  rt.nodeOps.insert(b, root, null);
  return { rt, root, a, b };
};
const listen = (node: MirrorElement, type: string, fn: (e: Ev) => void) =>
  node.addEventListener(type, fn as (ev: Event) => void);

const TOUCH = 32;
const PRIMARY = 64;
const POINTER_ONLY = 128;
const COMPAT_ONLY = 256;
interface Contact {
  id: number;
  primary: boolean;
  part?: number;
  x?: number;
  pressure?: number;
  width?: number;
  height?: number;
}
const packet = (c: Contact) => [
  TOUCH + (c.primary ? PRIMARY : 0) + (c.part ?? 0) + c.id * 512,
  1,
  c.x ?? 0,
  0,
  c.pressure ?? 0.5,
  0,
  0,
  0,
  0,
  c.width ?? 0,
  c.height ?? 0,
  NaN,
];
const fire = (rt: Rt, node: MirrorElement, name: keyof Rt["EV_CODES"], c: Contact, button: number) =>
  rt.host.dispatcher(node.__skId, rt.EV_CODES[name], c.x ?? 0, 0, button, 0, undefined, undefined, 0, 0, packet(c));

const POINTER = ["pointerdown", "pointermove", "pointerup", "pointercancel"];
const MOUSE = ["mousedown", "mousemove", "mouseup", "click"];

describe("touch pointers", () => {
  test("two contacts: their own ids, one primary, mouse events only from the tap after the lift", () => {
    const { rt, a, b } = world();
    const seen: string[] = [];
    for (const node of [a, b])
      for (const type of [...POINTER, ...MOUSE])
        listen(node, type, (e) =>
          seen.push(e.pointerType ? `${e.type}:${e.pointerType}:${e.pointerId}:${e.isPrimary}` : e.type),
        );
    const first = { id: 3, primary: true };
    const second = { id: 4, primary: false };
    fire(rt, a, "mousedown", first, 0);
    fire(rt, b, "mousedown", second, 0);
    fire(rt, b, "mousemove", second, 0);
    fire(rt, a, "mousemove", first, 0);
    fire(rt, b, "mouseup", second, 0);
    fire(rt, a, "mouseup", first, 0);
    const tap = { ...first, part: COMPAT_ONLY };
    fire(rt, a, "mousemove", tap, -1);
    fire(rt, a, "mousedown", tap, 0);
    fire(rt, a, "mouseup", tap, 0);
    fire(rt, a, "click", first, 0);
    expect(seen).toEqual([
      "pointerdown:touch:3:true",
      "pointerdown:touch:4:false",
      "pointermove:touch:4:false",
      "pointermove:touch:3:true",
      "pointerup:touch:4:false",
      "pointerup:touch:3:true",
      "mousemove",
      "mousedown",
      "mouseup",
      "click",
    ]);
    expect(a.hasPointerCapture(3)).toBe(false);
  });

  test("ten contacts at once keep ten captures, each released by its own lift", () => {
    const { rt, a, b } = world();
    const contacts = Array.from({ length: 10 }, (_, i) => ({ id: 3 + i, primary: i === 0 }));
    contacts.forEach((c, i) => fire(rt, i % 2 ? b : a, "mousedown", c, 0));
    expect(contacts.map((c, i) => (i % 2 ? b : a).hasPointerCapture(c.id))).toEqual(Array(10).fill(true));
    fire(rt, b, "mouseup", contacts[3]!, 0);
    expect(b.hasPointerCapture(6)).toBe(false);
    expect(a.hasPointerCapture(3)).toBe(true);
    expect(b.hasPointerCapture(4)).toBe(true);
  });

  test("width, height and pressure come from the contact; no geometry reads 1 by 1", () => {
    const { rt, a } = world();
    const seen: number[][] = [];
    for (const type of ["pointerdown", "pointerup"])
      listen(a, type, (e) => seen.push([e.width, e.height, e.pressure, e.buttons]));
    fire(rt, a, "mousedown", { id: 3, primary: true, width: 12, height: 18, pressure: 0.3 }, 0);
    fire(rt, a, "mouseup", { id: 3, primary: true }, 0);
    expect(seen).toEqual([
      [12, 18, 0.3, 1],
      [1, 1, 0, 0],
    ]);
  });

  test("implicit capture: gotpointercapture after pointerdown, lostpointercapture after pointerup", () => {
    const { rt, a } = world();
    const seen: string[] = [];
    for (const type of ["pointerdown", "gotpointercapture", "pointerup", "lostpointercapture"])
      listen(a, type, (e) => seen.push(`${e.type}:${e.pointerId}:${a.hasPointerCapture(e.pointerId)}`));
    const c = { id: 5, primary: false };
    fire(rt, a, "mousedown", c, 0);
    fire(rt, a, "mouseup", c, 0);
    expect(seen).toEqual([
      "pointerdown:5:true",
      "gotpointercapture:5:true",
      "pointerup:5:true",
      "lostpointercapture:5:false",
    ]);
    expect(rt.host.pointerCaptureCalls.map((x) => [x.pointerId, x.capture])).toEqual([
      [5, true],
      [5, false],
    ]);
  });

  test("releasePointerCapture in pointerdown leaves the contact uncaptured, with no capture events", () => {
    const { rt, a } = world();
    const seen: string[] = [];
    listen(a, "pointerdown", (e) => a.releasePointerCapture(e.pointerId));
    for (const type of ["gotpointercapture", "lostpointercapture"]) listen(a, type, (e) => seen.push(e.type));
    fire(rt, a, "mousedown", { id: 3, primary: true }, 0);
    expect(a.hasPointerCapture(3)).toBe(false);
    expect(seen).toEqual([]);
  });

  test("setPointerCapture moves a contact's capture; a contact that is not down is not a pointer", () => {
    const { rt, a, b } = world();
    const seen: string[] = [];
    listen(a, "pointerdown", (e) => b.setPointerCapture(e.pointerId));
    for (const node of [a, b])
      for (const type of ["gotpointercapture", "lostpointercapture"])
        listen(node, type, (e) => seen.push(`${e.type}@${node === a ? "a" : "b"}`));
    fire(rt, a, "mousedown", { id: 7, primary: false }, 0);
    expect(b.hasPointerCapture(7)).toBe(true);
    expect(seen).toEqual(["gotpointercapture@b"]);
    expect(() => a.setPointerCapture(99)).toThrow();
  });

  test("a cancelled pointerdown keeps its tap's mousedown, mousemove and mouseup away; mouseover and click come", () => {
    const { rt, a } = world();
    const seen: string[] = [];
    listen(a, "pointerdown", (e) => e.preventDefault());
    for (const type of ["pointermove", "pointerup", ...MOUSE, "mouseover"]) listen(a, type, (e) => seen.push(e.type));
    const c = { id: 3, primary: true };
    fire(rt, a, "mousedown", c, 0);
    fire(rt, a, "mousemove", c, 0);
    fire(rt, a, "mouseup", c, 0);
    const tap = { ...c, part: COMPAT_ONLY };
    fire(rt, a, "mouseover", tap, -1);
    fire(rt, a, "mousemove", tap, -1);
    fire(rt, a, "mousedown", tap, 0);
    fire(rt, a, "mouseup", tap, 0);
    fire(rt, a, "click", c, 0);
    expect(seen).toEqual(["pointermove", "pointerup", "mouseover", "click"]);
  });

  test("pointercancel ends a contact and releases its capture", () => {
    const { rt, a } = world();
    const seen: string[] = [];
    for (const type of ["pointercancel", "lostpointercapture"]) listen(a, type, (e) => seen.push(e.type));
    const c = { id: 9, primary: false };
    fire(rt, a, "mousedown", c, 0);
    fire(rt, a, "pointercancel", c, -1);
    expect(seen).toEqual(["pointercancel", "lostpointercapture"]);
    expect(a.hasPointerCapture(9)).toBe(false);
  });

  test("a finger's boundary events come apart: its pointer events, and its tap's mouse events", () => {
    const { rt, a } = world();
    const seen: string[] = [];
    for (const type of ["pointerout", "pointerleave", "mouseout", "mouseleave"])
      listen(a, type, (e) => seen.push(e.type));
    const c = { id: 3, primary: true };
    for (const part of [POINTER_ONLY, COMPAT_ONLY]) {
      fire(rt, a, "mouseout", { ...c, part }, -1);
      fire(rt, a, "mouseleave", { ...c, part }, -1);
    }
    expect(seen).toEqual(["pointerout", "pointerleave", "mouseout", "mouseleave"]);
  });

  test("a primary cancelled with no press seen still ends, and the mouse after it is a pointer of its own", () => {
    const { rt, a, b } = world();
    const seen: string[] = [];
    for (const node of [a, b])
      for (const type of ["pointercancel", "pointerup", "pointermove"])
        listen(node, type, (e) => seen.push(`${e.type}:${e.pointerType}:${e.pointerId}`));
    const c = { id: 3, primary: true };
    fire(rt, a, "mousemove", c, 0);
    fire(rt, a, "pointercancel", c, -1);
    rt.host.dispatcher(b.__skId, rt.EV_CODES.mousemove, 0, 0, -1, 0, undefined, undefined, 0, 0, undefined);
    expect(seen).toEqual(["pointermove:touch:3", "pointercancel:touch:3", "pointermove:mouse:1"]);
    expect(a.hasPointerCapture(3)).toBe(false);
    expect(() => a.setPointerCapture(3)).toThrow();
  });

  test("a cancelled pointerdown suppresses its own tap's mousedown only, not the next finger's", () => {
    const { rt, a } = world();
    const seen: number[] = [];
    listen(a, "pointerdown", (e) => {
      if (e.pointerId === 3) e.preventDefault();
    });
    listen(a, "mousedown", () => seen.push(seen.length));
    for (const id of [3, 4]) {
      fire(rt, a, "mousedown", { id, primary: true }, 0);
      fire(rt, a, "mouseup", { id, primary: true }, 0);
      fire(rt, a, "mousedown", { id, primary: true, part: COMPAT_ONLY }, 0);
      fire(rt, a, "mouseup", { id, primary: true, part: COMPAT_ONLY }, 0);
    }
    expect(seen).toEqual([0]);
  });

  test("a finger leaves the mouse's capture alone", () => {
    const { rt, a, b } = world();
    listen(a, "pointerdown", (e) => {
      if (e.pointerType === "mouse") a.setPointerCapture(e.pointerId);
    });
    rt.host.dispatcher(a.__skId, rt.EV_CODES.mousedown, 0, 0, 0, 0, undefined, undefined, 0, 0, undefined);
    fire(rt, b, "mousedown", { id: 3, primary: true }, 0);
    fire(rt, b, "mouseup", { id: 3, primary: true }, 0);
    expect(a.hasPointerCapture(1)).toBe(true);
  });
});

// TouchEvents (sk-tree's touch.rs `fire`): one per target, the touch list in the packet argument.
class FakeTouch {
  constructor(init: Record<string, unknown>) {
    Object.assign(this, init);
  }
}
class FakeTouchEvent extends Event {
  constructor(type: string, init: Record<string, unknown> = {}) {
    super(type, init as EventInit);
    for (const k of ["touches", "targetTouches", "changedTouches", "ctrlKey", "shiftKey", "altKey", "metaKey"])
      Object.defineProperty(this, k, { value: init[k], configurable: true });
  }
}
type T = { identifier: number; target: unknown; clientX: number; force: number; radiusX: number };
type TEv = Event & { touches: T[]; targetTouches: T[]; changedTouches: T[]; shiftKey: boolean };

const LISTED = 1;
const CHANGED = 2;
interface Point {
  id: number;
  at: MirrorElement;
  flags: number;
  x?: number;
}

const touchWorld = (navigator?: Record<string, unknown>) => {
  const rt = createRuntime({
    MouseEvent: FakeMouseEvent,
    globals: { Touch: FakeTouch, TouchEvent: FakeTouchEvent },
    ...(navigator ? { navigator } : {}),
  });
  rt.createApp({ render: () => null }).mount();
  const body = rt.global.document.body as unknown as MirrorElement;
  const a = rt.nodeOps.createElement("div");
  const b = rt.nodeOps.createElement("div");
  rt.nodeOps.insert(a, body, null);
  rt.nodeOps.insert(b, body, null);
  const send = (name: "touchstart" | "touchmove" | "touchend" | "touchcancel", to: MirrorElement, points: Point[]) =>
    rt.host.dispatcher(
      to.__skId,
      rt.EV_CODES[name],
      name === "touchcancel" ? 0 : 1,
      0,
      0,
      2,
      undefined,
      undefined,
      0,
      0,
      [points.length, ...points.flatMap((p) => [p.flags, p.id, p.at.__skId, p.x ?? 0, 0, 0, 0, 0, 0, 0, 0])],
    );
  return { rt, body, a, b, send };
};
const ids = (list: T[]) => list.map((t) => t.identifier);

describe("TouchEvent", () => {
  test("touches, targetTouches and changedTouches across two fingers on two elements", () => {
    const { a, b, send } = touchWorld();
    const seen: string[] = [];
    for (const [node, label] of [
      [a, "a"],
      [b, "b"],
    ] as const)
      for (const type of ["touchstart", "touchmove", "touchend"])
        node.addEventListener(type, (ev) => {
          const e = ev as TEv;
          seen.push(
            `${label}:${e.type} ${ids(e.touches)}|${ids(e.targetTouches)}|${ids(e.changedTouches)} ${e.shiftKey}`,
          );
        });
    const one = { id: 3, at: a };
    const two = { id: 4, at: b };
    send("touchstart", a, [{ ...one, flags: LISTED + CHANGED }]);
    send("touchstart", b, [
      { ...one, flags: LISTED },
      { ...two, flags: LISTED + CHANGED },
    ]);
    send("touchmove", a, [
      { ...one, flags: LISTED + CHANGED },
      { ...two, flags: LISTED },
    ]);
    send("touchend", a, [
      { ...two, flags: LISTED },
      { ...one, flags: CHANGED },
    ]);
    send("touchend", b, [{ ...two, flags: CHANGED }]);
    expect(seen).toEqual([
      "a:touchstart 3|3|3 true",
      "b:touchstart 3,4|4|4 true",
      "a:touchmove 3,4|3|3 true",
      "a:touchend 4||3 true",
      "b:touchend ||4 true",
    ]);
  });

  test("a touch stays with the element it started on, even once that is out of the tree", () => {
    const { rt, body, a, b, send } = touchWorld();
    const seen: string[] = [];
    a.addEventListener("touchmove", (e) => seen.push(`a:${(e as TEv).changedTouches[0]!.target === a}`));
    a.addEventListener("touchend", () => seen.push("a:end"));
    b.addEventListener("touchmove", () => seen.push("b"));
    rt.global.document.addEventListener("touchend", () => seen.push("document"));
    send("touchstart", a, [{ id: 3, at: a, flags: LISTED + CHANGED }]);
    send("touchmove", b, [{ id: 3, at: b, flags: LISTED + CHANGED }]);
    rt.nodeOps.remove(a);
    send("touchend", a, [{ id: 3, at: a, flags: CHANGED }]);
    expect(seen).toEqual(["a:true", "a:end"]);
    void body;
  });

  test("a touch's removed ancestors keep hearing it until it ends", () => {
    const { rt, body, send } = touchWorld();
    const card = rt.nodeOps.createElement("div");
    const span = rt.nodeOps.createElement("span");
    rt.nodeOps.insert(card, body, null);
    rt.nodeOps.insert(span, card, null);
    const seen: string[] = [];
    for (const type of ["touchmove", "touchend"]) card.addEventListener(type, (e) => seen.push(`card:${e.type}`));
    send("touchstart", span, [{ id: 3, at: span, flags: LISTED + CHANGED }]);
    rt.nodeOps.remove(card);
    send("touchmove", span, [{ id: 3, at: span, flags: LISTED + CHANGED }]);
    send("touchend", span, [{ id: 3, at: span, flags: CHANGED }]);
    expect(seen).toEqual(["card:touchmove", "card:touchend"]);
  });

  test("a touch the runtime never saw start goes nowhere, whatever node the host names", () => {
    const { a, send } = touchWorld();
    const seen: string[] = [];
    a.addEventListener("touchmove", (e) => seen.push(e.type));
    a.addEventListener("touchend", (e) => seen.push(e.type));
    send("touchmove", a, [{ id: 7, at: a, flags: LISTED + CHANGED }]);
    send("touchend", a, [{ id: 7, at: a, flags: CHANGED }]);
    expect(seen).toEqual([]);
  });

  test("a passive listener cannot cancel; window, document and body listeners are passive by default", () => {
    const { rt, a, send } = touchWorld();
    const cancelable: boolean[] = [];
    a.addEventListener("touchstart", (e) => (cancelable.push(e.cancelable), e.preventDefault()), { passive: true });
    rt.global.document.addEventListener("touchmove", (e) => {
      const ev = e as unknown as Event;
      cancelable.push(ev.cancelable);
      ev.preventDefault();
    });
    expect(send("touchstart", a, [{ id: 3, at: a, flags: LISTED + CHANGED }])).toBe(true);
    expect(send("touchmove", a, [{ id: 3, at: a, flags: LISTED + CHANGED }])).toBe(true);
    a.addEventListener("touchmove", (e) => e.preventDefault());
    expect(send("touchmove", a, [{ id: 3, at: a, flags: LISTED + CHANGED }])).toBe(false);
    expect(cancelable).toEqual([false, false, true]);
  });

  test("a cancelled touchstart or touchend answers the host; touchcancel cannot be cancelled", () => {
    const { a, send } = touchWorld();
    const cancelable: boolean[] = [];
    for (const type of ["touchstart", "touchend", "touchcancel"])
      a.addEventListener(type, (e) => (cancelable.push(e.cancelable), e.preventDefault()));
    expect(send("touchstart", a, [{ id: 3, at: a, flags: LISTED + CHANGED }])).toBe(false);
    expect(send("touchend", a, [{ id: 3, at: a, flags: CHANGED }])).toBe(false);
    send("touchstart", a, [{ id: 4, at: a, flags: LISTED + CHANGED }]);
    expect(send("touchcancel", a, [{ id: 4, at: a, flags: CHANGED }])).toBe(true);
    expect(cancelable).toEqual([true, true, true, false]);
  });

  test("ontouchstart is there only with a touch screen", () => {
    const without = touchWorld();
    expect("ontouchstart" in without.rt.global).toBe(false);
    expect("ontouchstart" in without.a).toBe(false);
    const { rt, a, send } = touchWorld({ maxTouchPoints: 10 });
    expect("ontouchstart" in rt.global).toBe(true);
    const seen: string[] = [];
    (a as unknown as { ontouchstart: (e: Event) => boolean }).ontouchstart = (e) => (seen.push(e.type), false);
    expect(send("touchstart", a, [{ id: 3, at: a, flags: LISTED + CHANGED }])).toBe(false);
    expect(seen).toEqual(["touchstart"]);
  });
});
