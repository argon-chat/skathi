import { createApp, h } from "@skathi-native/runtime";
import "./state-transitions.css";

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
        ["first", "second"].map((id) => h("button", { id })),
      ),
    ]),
}).mount();
