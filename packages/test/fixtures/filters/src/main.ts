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
  "backdrop-bright-gray": (at) => glass(at, "red", { style: "backdrop-filter:brightness(2) grayscale(1)" }),
  "backdrop-gray-bright": (at) => glass(at, "red", { style: "backdrop-filter:grayscale(1) brightness(2)" }),
  "backdrop-blur": (at) => glass(at, "blue", { style: "backdrop-filter:brightness(1.5) blur(4px)" }),
  both: (at) =>
    glass(at, "blue", { style: "backdrop-filter:brightness(2);filter:brightness(0)" }, [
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

createApp({
  render: () =>
    h(
      "main",
      {},
      Object.entries(cells).map(([id, cell], i) =>
        cell({ id, class: "cell", style: `left:${10 + (i % 7) * 80}px;top:${10 + Math.floor(i / 7) * 80}px` }),
      ),
    ),
}).mount("#app");
