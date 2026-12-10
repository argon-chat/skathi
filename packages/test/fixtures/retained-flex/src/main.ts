import { createApp, h, ref } from "@skathi-native/runtime";
import "./flex.css";

// A list of choices stacked in a column: one fits on a line, the others wrap to two. The items keep
// the `flex: 1` of the row they were written for, which in a column whose height is its content
// leaves each at its own height. The ticking counter outside the list keeps frames coming, so the
// list is offered a cache boundary and then replayed from it.
const LABELS = [
  "Autoselect device",
  "Speakers (High Definition Audio Device with a long name)",
  "Headphones (Wireless Stereo Headset, hands-free profile)",
  "Digital Output (S/PDIF optical port on the rear panel)",
];

const tick = ref(0);
setInterval(() => tick.value++, 50);

createApp({
  render: () =>
    h("div", { id: "root" }, [
      h("span", { id: "tick" }, String(tick.value)),
      h(
        "div",
        { id: "stack" },
        LABELS.map((label, i) => h("button", { class: "opt", "data-opt": String(i) }, label)),
      ),
    ]),
}).mount();
