import { createApp, h } from "@skathi-native/runtime";
import { cases, PIXEL, type Item } from "./cases";
import "./inline-layout.css";

type Child = string | ReturnType<typeof h>;

function node(item: Item, next: () => string): Child {
  if (typeof item === "string") return item;
  const [tag, style, ...children] = item;
  if (typeof tag !== "string" || typeof style !== "string") throw new TypeError("not an element");
  return h(
    tag,
    { "data-k": next(), ...(style ? { style } : {}), ...(tag === "img" ? { src: PIXEL } : {}) },
    children.map((child) => node(child, next)),
  );
}

createApp({
  setup() {
    return () =>
      h(
        "div",
        { id: "root" },
        Object.entries(cases).map(([name, item]) => {
          let n = 0;
          return h("div", { class: "case", id: name }, [node(item, () => String(n++))]);
        }),
      );
  },
}).mount();
