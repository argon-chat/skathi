import { createApp, h, reactive } from "@skathi-native/runtime";
import "./svg-paint.css";

const state = reactive({ alt: false });

const square = (attrs: Record<string, unknown> = {}) =>
  h("rect", { x: "10", y: "10", width: "80", height: "40", ...attrs });

const cells = () => [
  h("div", { id: "dock", class: "cell dock" }, [
    h("svg", { id: "outline", class: ["outline", { alt: state.alt }], width: "100", height: "60" }, [
      h("path", { d: "M10 10 H90 V50 H10 Z" }),
    ]),
  ]),
  h("svg", { id: "attr-loses", class: "cell attr-loses", fill: "rgb(0, 0, 255)", width: "100", height: "60" }, [
    square(),
  ]),
  h("svg", { id: "inner-rule", class: "cell inner-rule", width: "100", height: "60" }, [
    square({ fill: "rgb(0, 0, 255)" }),
  ]),
  h("svg", { id: "inline-wins", class: "cell inline-wins", width: "100", height: "60" }, [
    square({ style: { fill: "rgb(0, 160, 0)" } }),
  ]),
  h("svg", { id: "inherit-loses", class: "cell inherit-loses", width: "100", height: "60" }, [
    square({ fill: "rgb(0, 160, 0)" }),
  ]),
  h("svg", { id: "shadowed", class: "cell shadowed", viewBox: "0 0 60 60" }, [
    h("circle", { cx: "30", cy: "30", r: "20" }),
  ]),
  h("div", { class: ["cell", "palette", { alt: state.alt }] }, [
    h("svg", { id: "palette", width: "120", height: "30", viewBox: "0 0 120 30" }, [
      h("rect", { x: 3, y: 7, width: 14, height: 16, fill: "var(--accent)" }),
      h("rect", { x: 23, y: 7, width: 14, height: 16, fill: "none", stroke: "var(--accent)", "stroke-width": 4 }),
      h("rect", { x: 43, y: 7, width: 14, height: 16, class: "ink", fill: "currentColor" }),
      h("rect", {
        x: 63,
        y: 7,
        width: 14,
        height: 16,
        class: "ink",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": 4,
      }),
      h("g", { class: "ink", fill: "currentColor", stroke: "currentColor" }, [
        h("circle", { cx: 90, cy: 15, r: 7 }),
        h("line", { x1: 103, x2: 117, y1: 7, y2: 7, "stroke-width": 4 }),
      ]),
    ]),
  ]),
];

(globalThis as Record<string, unknown>).__SK_TEST_SVG__ = {
  state,
  toggle(): boolean {
    state.alt = !state.alt;
    return state.alt;
  },
};

createApp({
  render: () => h("div", { id: "root" }, cells()),
}).mount();
