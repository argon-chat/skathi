import { createApp, h, ref } from "@skathi-native/runtime";

const layout = ref({ offset: 0, count: 8 });
(globalThis as Record<string, unknown>).__skTable = (offset: number, count: number) => {
  layout.value = { offset, count };
};
createApp({
  render: () =>
    h(
      "div",
      { id: "root", style: { position: "relative", width: "100%", height: "100%", background: "#000" } },
      Array.from({ length: layout.value.count }, (_, i) =>
        h("div", {
          id: `tile${i}`,
          style: {
            position: "absolute",
            left: "0px",
            top: `${i * 60}px`,
            width: "280px",
            height: "60px",
            "--shading": `table${layout.value.offset + i}()`,
          },
        }),
      ),
    ),
}).mount("#app");
