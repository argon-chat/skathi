import { createApp, h, ref } from "@skathi-native/runtime";
import "./timeline.css";

const log: string[] = [];
/** Above 0, a scroller of that key. */
const scroller = ref(0);
Object.assign(globalThis, { animationLog: log, scroller });
const note = (e: AnimationEvent) => log.push(`${e.type.replace("animation", "")} ${e.animationName}`);

const cards = Array.from({ length: 10 }, (_, i) => h("div", { class: "card", id: `card${i}` }));

createApp({
  render: () =>
    h("div", { id: "root" }, [
      h("div", { id: "bar" }),
      h("div", { id: "port", tabindex: 0 }, cards),
      h("div", { id: "outer" }, [
        h("div", { class: "space" }),
        h("div", { id: "inner" }, [h("div", { id: "deep" }), h("div", { class: "space" })]),
        h("div", { class: "space" }),
      ]),
      h("div", { id: "room" }, [
        h("div", { id: "lead" }),
        h("div", { id: "section" }, [h("div", { id: "stuck" })]),
        h("div", { class: "space" }),
      ]),
      scroller.value > 0 ? h("div", { id: "passing", key: scroller.value }, [h("div")]) : null,
      h("div", { id: "strip" }, [h("div", { id: "red" }), h("div", { id: "lime" })]),
      h("div", { id: "dot" }),
      h("div", { id: "pushed" }, [h("div", { id: "growing" }), h("div", { id: "follower" })]),
      h("div", {
        id: "ranged",
        onAnimationstart: note,
        onAnimationend: note,
        onAnimationcancel: note,
      }),
    ]),
}).mount();
