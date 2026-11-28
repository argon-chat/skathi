import { createApp, defineComponent, h } from "@skathi-native/runtime";
import "./touch.css";

const state = {
  log: [] as string[],
  /** A pad's listener cancels this TouchEvent. */
  prevent: null as string | null,
  /** The document's touchstart listener, passive by default, tries to cancel. */
  documentPrevents: false,
};
(globalThis as { __SK_TEST_TOUCH__?: unknown }).__SK_TEST_TOUCH__ = state;

interface TouchPoint {
  identifier: number;
  force: number;
  radiusX: number;
  radiusY: number;
}
interface TouchEvent extends Event {
  touches: ArrayLike<TouchPoint>;
  targetTouches: ArrayLike<TouchPoint>;
  changedTouches: ArrayLike<TouchPoint>;
}

const where = (e: Event) => (e.currentTarget as Element).id;
const ids = (list: ArrayLike<TouchPoint>) => Array.from(list, (t) => `:${t.identifier}`).join("");
const touchLine = (e: TouchEvent) => {
  const first = e.changedTouches[0];
  const shape = first ? `:f${first.force.toFixed(2)}:r${first.radiusX}x${first.radiusY}` : "";
  return `${e.type}@${where(e)}:${e.cancelable ? "c" : "n"}:touches${ids(e.touches)}:target${ids(e.targetTouches)}:changed${ids(e.changedTouches)}${shape}`;
};
const onTouch = (e: TouchEvent) => {
  state.log.push(touchLine(e));
  if (state.prevent === e.type) e.preventDefault();
};
document.addEventListener("touchstart", (e) => {
  if (state.documentPrevents) e.preventDefault();
});
const pointer = (e: PointerEvent) =>
  `${e.type}@${where(e)}:${e.pointerType}:${e.pointerId}:${e.isPrimary ? "primary" : "other"}:b${e.buttons}:p${e.pressure.toFixed(2)}:${e.width}x${e.height}`;

const pad = (id: string) => ({
  id,
  onPointerdown: (e: PointerEvent) => state.log.push(pointer(e)),
  onPointermove: (e: PointerEvent) => state.log.push(pointer(e)),
  onPointerup: (e: PointerEvent) => state.log.push(pointer(e)),
  onPointercancel: (e: PointerEvent) => state.log.push(`pointercancel@${where(e)}:${e.pointerId}`),
  onPointerover: (e: PointerEvent) => state.log.push(`pointerover@${where(e)}:${e.pointerId}`),
  onPointerout: (e: PointerEvent) => state.log.push(`pointerout@${where(e)}:${e.pointerId}`),
  onPointerleave: (e: PointerEvent) => state.log.push(`pointerleave@${where(e)}:${e.pointerId}`),
  onMouseover: () => state.log.push(`mouseover@${id}`),
  onMouseout: () => state.log.push(`mouseout@${id}`),
  onMouseleave: () => state.log.push(`mouseleave@${id}`),
  onGotpointercapture: (e: PointerEvent) => state.log.push(`got@${where(e)}:${e.pointerId}`),
  onLostpointercapture: (e: PointerEvent) => state.log.push(`lost@${where(e)}:${e.pointerId}`),
  onTouchstart: onTouch,
  onTouchmove: onTouch,
  onTouchend: onTouch,
  onTouchcancel: onTouch,
  onMousemove: () => state.log.push(`mousemove@${id}`),
  onMousedown: () => state.log.push(`mousedown@${id}`),
  onMouseup: () => state.log.push(`mouseup@${id}`),
  onClick: () => state.log.push(`click@${id}`),
});

const rows = (n: number) => Array.from({ length: n }, (_, i) => h("div", { class: "row" }, String(i)));
const gesture = (e: Event & { scale?: number }) =>
  state.log.push(`${e.type}@${where(e)}:${(e.scale ?? 0) > 1 ? "out" : (e.scale ?? 0) < 1 ? "in" : "one"}`);
const zoomPad = (id: string) => ({
  id,
  onGesturestart: gesture,
  onGesturechange: gesture,
  onGestureend: gesture,
  onWheel: (e: WheelEvent) => state.log.push(`wheel@${id}:${e.ctrlKey ? "ctrl" : "plain"}:${Math.sign(e.deltaY)}`),
  onPointercancel: (e: PointerEvent) => state.log.push(`pointercancel@${id}:${e.pointerId}`),
});

const Root = defineComponent({
  setup() {
    return () =>
      h("div", { id: "page" }, [
        h("div", pad("left")),
        h("div", pad("right")),
        h("div", pad("list"), rows(10)),
        h("div", { id: "snap" }, rows(5)),
        h("div", {
          ...pad("menu"),
          onContextmenu: (e: MouseEvent) => {
            state.log.push(`contextmenu@menu:b${e.button}`);
            e.preventDefault();
          },
        }),
        h("div", zoomPad("zoom")),
        h("div", zoomPad("flat")),
      ]);
  },
});

createApp(Root).mount("#app");
