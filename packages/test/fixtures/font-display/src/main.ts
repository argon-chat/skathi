import { createApp, h } from "@skathi-native/runtime";
import "./fonts.css";

const TEXT = "WWWWiiii";
const status = (family: string) => [...document.fonts].find((f) => f.family === family)?.status ?? "absent";
const width = (id: string) => document.getElementById(id)!.getBoundingClientRect().width;
const probe = (id: string) => h("div", { class: "row" }, [h("div", { id, class: "probe" }, TEXT)]);

createApp({
  render: () => h("div", { id: "root" }, [probe("block"), probe("swap")]),
}).mount();

// Right after mount, which installs the sheet: the statuses before any text has asked, then the
// first layout, which the width reads force.
const block = status("SK Block");
const swap = status("SK Swap");
const boot = { block, swap, blockWidth: width("block"), swapWidth: width("swap") };
(globalThis as unknown as { __SK_TEST_FONT_DISPLAY__: unknown }).__SK_TEST_FONT_DISPLAY__ = { boot };
