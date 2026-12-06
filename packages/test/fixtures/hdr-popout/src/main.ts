import { createApp, h, ref, SkWindow } from "@skathi-native/runtime";
import { appHost } from "skathi:app";

const popout = ref(0);
Object.assign(globalThis, {
  popoutId: () => popout.value,
  hostCall: (name: string, ...args: unknown[]) => appHost.call(name, ...args),
});

// Nothing here animates: after their first frame neither window has a reason to draw.
createApp({
  render: () =>
    h("div", { style: "padding: 24px; color: #ddd; background: #111; height: 100%" }, [
      "main",
      h(
        SkWindow,
        {
          title: "Idle",
          bounds: { x: 80, y: 80, width: 320, height: 240 },
          onOpen: (id: number) => (popout.value = id),
        },
        { default: () => h("div", { style: "padding: 24px; color: #ddd; background: #111; height: 100%" }, "idle") },
      ),
    ]),
}).mount();
