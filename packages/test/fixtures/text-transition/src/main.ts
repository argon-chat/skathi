import { createApp, h, ref } from "@skathi-native/runtime";
import "./page.css";

const price = ref("$9.50");
const looks = ["plain", "spaced", "centered", "shadow", "fill", "tabular", "underlined"];
Object.assign(globalThis, { price });

createApp({
  render: () =>
    h("main", {}, [
      // What ends a transition must be the picture of text that never had one.
      ...looks.flatMap((look, i) => [
        h("div", { id: look, class: ["box", "quick", look], style: `left:10px;top:${10 + i * 44}px` }, price.value),
        h("div", { id: `${look}-twin`, class: ["box", look], style: `left:210px;top:${10 + i * 44}px` }, price.value),
      ]),
      h("div", { id: "half", class: "box big held", style: "left:420px;top:10px" }, "1"),
      h("div", { id: "other", class: "box big held", style: "left:420px;top:130px" }, "8"),
      h("div", { id: "row", class: "row" }, [
        h("i", { id: "before" }),
        h("b", { id: "count", class: "held" }, "5"),
        "\u2588",
        h("i", { id: "after" }),
      ]),
      h("div", { id: "hidden", class: "box big held", style: "left:520px;top:10px" }, "1"),
      h("div", { id: "counter", class: "box quick", style: "left:420px;top:330px" }, "0"),
      h(
        "div",
        { id: "many" },
        Array.from({ length: 30 }, (_, line) =>
          h(
            "div",
            {},
            Array.from({ length: 50 }, (_, i) =>
              h("span", { id: `cell-${line * 50 + i}`, class: "quick" }, String(line * 50 + i)),
            ),
          ),
        ),
      ),
    ]),
}).mount("#app");
