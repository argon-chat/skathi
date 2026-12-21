import { createApp, h } from "@skathi-native/runtime";
import "./state-transitions.css";

const icon = (id: string, attrs: Record<string, unknown> = {}) =>
  h("div", { class: "holder", id: `${id}-holder` }, [
    h("svg", { id, class: "icon", viewBox: "0 0 24 24", ...attrs }, [
      h("rect", { width: 24, height: 24, fill: "currentColor" }),
    ]),
  ]);

const panel = (id: string, attrs: Record<string, unknown> = {}, children: ReturnType<typeof h>[] = []) =>
  h("div", { id, class: "panel", ...attrs }, children);

createApp({
  render: () =>
    h("div", { id: "root" }, [
      panel("plain"),
      panel("focused", { tabindex: -1 }),
      panel("within", {}, [h("div", { id: "inner", tabindex: -1 })]),
      panel("hovered"),
      panel("pressed"),
      panel("own", { tabindex: -1 }),
      panel(
        "group",
        {},
        ["first", "second", "third"].map((id) => h("button", { id })),
      ),
      icon("icon-half", { tabindex: -1 }),
      icon("icon-focus", { tabindex: -1 }),
      icon("icon-within", { tabindex: -1 }),
      icon("icon-hover"),
      icon("icon-active"),
      icon("icon-group"),
    ]),
}).mount();
