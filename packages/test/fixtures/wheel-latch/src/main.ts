// A scroll box inside a scroll box, with something to start a gesture on above the inner one.
import { createApp, h } from "@skathi-native/runtime";

const targets: string[] = [];
addEventListener("wheel", (e) => targets.push((e.target as Element).id));
(globalThis as { __SK_TEST_LATCH__?: unknown }).__SK_TEST_LATCH__ = targets;

createApp({
  setup() {
    return () =>
      h("div", { id: "root" }, [
        h("div", { id: "outer", style: { height: "400px", overflow: "auto", background: "#202830" } }, [
          h("div", { id: "above", style: { height: "120px" } }, [h("div", { id: "row", style: { height: "120px" } })]),
          h("div", { id: "inner", style: { height: "160px", overflow: "auto", background: "#406080" } }, [
            h("div", { id: "text", style: { height: "2000px" } }),
          ]),
          h("div", { id: "below", style: { height: "1600px" } }),
        ]),
      ]);
  },
}).mount();
