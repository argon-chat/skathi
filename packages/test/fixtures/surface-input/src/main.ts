import { createApp, h, ref } from "@skathi-native/runtime";
import { appHost } from "skathi:app";

const padShown = ref(true);
const padDisplayed = ref(true);

const mark = (e: Event) => {
  const key = e instanceof KeyboardEvent ? ` ${e.code}` : "";
  void appHost.call("inputMark", `page: ${e.type}${key}`);
  e.preventDefault();
};

Object.assign(globalThis, {
  hostCall: (name: string, ...args: unknown[]) => appHost.call(name, ...args),
  active: () => document.activeElement?.id ?? "",
  showPad: (on: boolean) => (padShown.value = on),
  displayPad: (on: boolean) => (padDisplayed.value = on),
  lock: () => {
    document.getElementById("pad")?.addEventListener("click", (e) => {
      (e.currentTarget as HTMLElement).requestPointerLock().catch(() => {});
    });
  },
});

const at = (left: number, top: number, width: number, height: number, extra = "") =>
  `position: absolute; left: ${left}px; top: ${top}px; width: ${width}px; height: ${height}px; ${extra}`;

createApp({
  render: () =>
    h("div", { id: "root", style: "position: absolute; inset: 0; background: #ffffff" }, [
      padShown.value
        ? h("sk-surface", {
            id: "pad",
            name: "pad",
            style: at(20, 20, 200, 100, padDisplayed.value ? "" : "display: none"),
            onKeydown: mark,
          })
        : null,
      h("input", { id: "field", style: at(20, 140, 120, 30) }),
      h("sk-surface", { id: "aside", name: "aside", nofocus: "", style: at(160, 140, 60, 30) }),
      h("div", { id: "scroller", style: at(240, 20, 220, 160, "overflow: auto") }, [
        h("div", { style: "position: relative; height: 600px" }, [
          h("sk-surface", {
            id: "turned",
            name: "turned",
            style: at(
              40,
              100,
              100,
              60,
              "box-sizing: border-box; padding: 6px 0 0 8px; border: 2px solid #000; transform: rotate(90deg) scale(1.5)",
            ),
          }),
        ]),
      ]),
    ]),
}).mount();
