import { createApp, Fragment, h, ref, SkWindow } from "@skathi-native/runtime";
import { appHost } from "skathi:app";

const page = ref("#808080");
const layer = ref(false);
const popout = ref<Record<string, unknown> | null>(null);
Object.assign(globalThis, {
  setPage: (color: string) => ((page.value = color), "ok"),
  setLayer: (on: boolean) => ((layer.value = on), "ok"),
  setPopout: (props: Record<string, unknown> | null) => ((popout.value = props), "ok"),
  hostCall: (name: string, ...args: unknown[]) => appHost.call(name, ...args),
});

createApp({
  render: () =>
    h(Fragment, null, [
      layer.value
        ? h("sk-layer", { name: "plasma", style: "position: absolute; inset: 0" })
        : h("div", { id: "page", style: `position: absolute; inset: 0; background: ${page.value}` }),
      popout.value
        ? h(SkWindow, { title: "Skathi — corners pop-out", chrome: "hidden", ...popout.value }, () =>
            h("div", { style: "position: absolute; inset: 0; background: #0080ff" }),
          )
        : null,
    ]),
}).mount();
