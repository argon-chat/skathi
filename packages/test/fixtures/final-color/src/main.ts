import { appWindow, createApp, h, SkWindow } from "@skathi-native/runtime";

let popout = 0;
Object.assign(globalThis, {
  popoutId: () => popout,
  grade: (offset: number, id?: number) => {
    const values = new Float32Array(16);
    values.set([1, 1, 1]);
    values[15] = offset;
    appWindow.setFinalColorParams(values, id);
    values.fill(0);
  },
});

createApp({
  render: () =>
    h("div", { style: "height: 100%; background: red" }, [
      h(
        SkWindow,
        {
          title: "Output",
          bounds: { x: 80, y: 80, width: 320, height: 240 },
          onOpen: (id: number) => (popout = id),
        },
        { default: () => h("div", { style: "height: 100%; background: blue" }) },
      ),
    ]),
}).mount();
