import { createApp, h, type VNode } from "@skathi-native/runtime";
import "./mesh.css";

// Four by four pixels of #336699.
const IMAGE =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR42mMwTpsJRwzEcQDrIxMhKmJgcwAAAABJRU5ErkJggg==";

const cells: Record<string, (props: Record<string, unknown>) => VNode> = {
  moved: (at) => h("div", at),
  tiled: (at) => h("div", at),
  rounded: (at) => h("div", at),
  alpha: (at) => h("div", at),
  stack: (at) =>
    h("div", {
      ...at,
      style: `${at.style};background:mesh-gradient(2 2, #0000, red, #0000, red), url(${IMAGE})`,
    }),
  "text-fill": (at) => h("div", at, "\u2588\u2588"),
  mask: (at) => h("div", at),
  "mask-boxes": (at) => h("div", at),
  generated: (at) => h("div", at),
  lengths: (at) => h("div", at),
  zoomed: (at) => h("div", at, [h("div", { class: "half" })]),
  fade: (at) => h("div", at),
  keyframes: (at) => h("div", at, [h("p", {}, "Text over the gradient")]),
  script: (at) => h("div", at),
};

createApp({
  render: () =>
    h(
      "main",
      {},
      Object.entries(cells).map(([id, cell], i) =>
        cell({ id, class: "cell", style: `left:${10 + (i % 5) * 120}px;top:${10 + Math.floor(i / 5) * 120}px` }),
      ),
    ),
}).mount("#app");
