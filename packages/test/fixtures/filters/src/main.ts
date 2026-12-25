import { createApp, h, type VNode } from "@skathi-native/runtime";
import "./filters.css";

// Four by four pixels of #336699.
const IMAGE =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR42mMwTpsJRwzEcQDrIxMhKmJgcwAAAABJRU5ErkJggg==";

const cells: Record<string, (props: Record<string, unknown>) => VNode> = {
  "bright-gray": (at) => h("div", { ...at, class: "cell red", style: `${at.style};filter:brightness(2) grayscale(1)` }),
  "gray-bright": (at) => h("div", { ...at, class: "cell red", style: `${at.style};filter:grayscale(1) brightness(2)` }),
  black: (at) =>
    h("div", { ...at, style: `${at.style};filter:brightness(0)` }, [h("div", { class: "fill red" }, "text")]),
  translucent: (at) => h("div", { ...at, style: `${at.style};background:rgb(51 102 153 / 0.5);filter:brightness(2)` }),
  nested: (at) =>
    h("div", { ...at, style: `${at.style};filter:grayscale(1)` }, [
      h("div", { class: "fill red", style: "filter:brightness(2)" }),
    ]),
  image: (at) => h("img", { ...at, src: IMAGE, style: `${at.style};filter:grayscale(1) brightness(1.5)` }),
  text: (at) =>
    h(
      "div",
      {
        ...at,
        style: `${at.style};filter:grayscale(1);color:red;font:100px/60px sans-serif;overflow:hidden;text-indent:-10px`,
      },
      "\u2588\u2588",
    ),
  shadow: (at) =>
    h("div", {
      ...at,
      class: "cell blue",
      style: `${at.style};width:30px;height:30px;filter:grayscale(1) drop-shadow(30px 30px 0 red)`,
    }),
  "svg-shadow": (at) =>
    h(
      "svg",
      {
        ...at,
        width: "30",
        height: "30",
        viewBox: "0 0 30 30",
        style: `${at.style};width:30px;height:30px;filter:brightness(0) drop-shadow(30px 30px 0 red)`,
      },
      [h("rect", { width: "30", height: "30", fill: "blue" })],
    ),
  "svg-box-shadow": (at) =>
    h(
      "svg",
      {
        ...at,
        width: "30",
        height: "30",
        viewBox: "0 0 30 30",
        style:
          `${at.style};box-sizing:border-box;width:35px;height:30px;background:#336699;border-right:5px solid #ff9900;` +
          "filter:grayscale(1) drop-shadow(30px 30px 0 red)",
      },
      [h("rect", { width: "15", height: "30", fill: "blue" })],
    ),
  "url-backdrop": (at) => glass(at, "blue", { style: "backdrop-filter:brightness(1.5);filter:url(#swap)" }),
  "url-both": (at) =>
    glass(at, "blue", { style: "backdrop-filter:brightness(1.5) blur(4px);filter:url(#half)" }, [
      h("div", { class: "red", style: "width:30px;height:60px" }),
    ]),
  // A white row of pixels, then a black one.
  "backdrop-clip": (at) =>
    h("div", at, [
      ...Array.from({ length: 30 }, (_, i) =>
        h("div", { style: `position:absolute;top:${i * 2 + 1}px;width:60px;height:1px;background:black` }),
      ),
      h("div", { class: "fill", style: "backdrop-filter:brightness(2) blur(8px)" }),
    ]),
  "backdrop-bright-gray": (at) => glass(at, "red", { style: "backdrop-filter:brightness(2) grayscale(1)" }),
  "backdrop-gray-bright": (at) => glass(at, "red", { style: "backdrop-filter:grayscale(1) brightness(2)" }),
  "backdrop-blur": (at) => glass(at, "blue", { style: "backdrop-filter:brightness(1.5) blur(4px)" }),
  both: (at) =>
    glass(at, "blue", { style: "backdrop-filter:brightness(2);filter:grayscale(1)" }, [
      h("div", { class: "red", style: "width:30px;height:60px" }),
    ]),
  "tw-both": (at) => h("div", { ...at, class: "cell blue grayscale brightness-50" }),
  "tw-backdrop": (at) => glass(at, "blue", { class: "fill backdrop-grayscale backdrop-brightness-50" }),
  fade: (at) => h("div", { ...at, class: "cell blue" }),
  keyframes: (at) => glass(at, "blue", { id: "dim" }),
  script: (at) => h("div", { ...at, class: "cell blue" }),
  video: (at) => h("video", { ...at, src: "/src/clip-tiny.mp4", muted: true }),
  "gray-video": (at) =>
    h("video", { ...at, src: "/src/clip-tiny.mp4", muted: true, style: `${at.style};filter:grayscale(1)` }),
  round: (at) => rounded(at, ""),
  "round-filtered": (at) => rounded(at, "filter:brightness(0.5)"),
};

function rounded(at: Record<string, unknown>, style: string) {
  return h("div", { ...at, style: `${at.style};border-radius:20px;overflow:hidden` }, [
    h("div", { class: "fill", style: `background:black;${style}` }),
  ]);
}

function glass(at: Record<string, unknown>, behind: string, props: Record<string, unknown>, children: VNode[] = []) {
  return h("div", { ...at, class: `cell ${behind}` }, [h("div", { class: "fill", ...props }, children)]);
}

const matrix = (id: string, values: string) =>
  h("filter", { id, "color-interpolation-filters": "sRGB" }, [h("feColorMatrix", { type: "matrix", values })]);

createApp({
  render: () =>
    h("main", {}, [
      h("svg", { width: "0", height: "0" }, [
        matrix("swap", "0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 1 0"),
        matrix("half", "0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 0.5 0"),
      ]),
      ...Object.entries(cells).map(([id, cell], i) =>
        cell({ id, class: "cell", style: `left:${10 + (i % 7) * 80}px;top:${10 + Math.floor(i / 7) * 80}px` }),
      ),
    ]),
}).mount("#app");
