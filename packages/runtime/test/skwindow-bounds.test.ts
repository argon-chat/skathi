import { afterEach, expect, test } from "bun:test";
import { createRenderer, h, nextTick, ref } from "@vue/runtime-core";
import { SkWindow } from "../src/skwindow-vue";
import type { SkWindowRect } from "../src/skwindow";

const globals = globalThis as Record<string, unknown>;
const original = new Map<string, unknown>();
const set = (name: string, value: unknown) => {
  original.set(name, globals[name]);
  globals[name] = value;
};
afterEach(() => {
  for (const [name, value] of original) {
    if (value === undefined) delete globals[name];
    else globals[name] = value;
  }
  original.clear();
});

test("SkWindow applies live and pre-open bounds without remounting or activating", async () => {
  const opened: unknown[] = [];
  const changed: Array<Record<string, unknown>> = [];
  const closed: number[] = [];
  let event: (kind: string, data: string) => void = () => {};
  set("__sk_window_open", (id: number, options: string, _close: unknown, onEvent: typeof event) => {
    opened.push([id, JSON.parse(options)]);
    event = onEvent;
  });
  set("__sk_window_set_options", (_id: number, options: string) => changed.push(JSON.parse(options)));
  set("__sk_window_close", (id: number) => closed.push(id));
  let id = 0;
  const renderer = createRenderer<object, { children: object[] }>({
    createElement: () => ({ __skId: ++id, children: [] }),
    createText: () => ({}),
    createComment: () => ({}),
    setText() {},
    setElementText() {},
    patchProp() {},
    remove() {},
    insert: (node, parent) => parent.children.push(node),
    parentNode: () => null,
    nextSibling: () => null,
  });
  const bounds = ref({ x: 10, y: 20, width: 300, height: 180 });
  const component = ref<InstanceType<typeof SkWindow> | null>(null);
  const verbs: string[] = [];
  const snapshots: boolean[][] = [];
  const snapshot = () => snapshots.push([component.value!.maximized, component.value!.minimized]);
  set("__sk_window_control", (_id: number, verb: string) => verbs.push(verb));
  const moves: SkWindowRect[] = [];
  const focuses: number[] = [];
  set("__sk_window_focus", (node: number) => focuses.push(node));
  set("__sk_window_bounds", () => JSON.stringify(bounds.value));
  const app = renderer.createApp({
    render: () =>
      h(SkWindow, {
        ref: component,
        bounds: bounds.value,
        activate: false,
        maximized: true,
        onMaximize: snapshot,
        onUnmaximize: snapshot,
        onMinimize: snapshot,
        onRestore: snapshot,
        contentProtection: true,
        lowLatencySurface: true,
        corner: "small",
        shadow: false,
        onMove: (rect) => moves.push(rect),
      }),
  });
  app.mount({ children: [] });
  expect(opened).toHaveLength(1);
  expect(opened[0]).toEqual([
    expect.any(Number),
    expect.objectContaining({ maximized: true, lowLatencySurface: true, corner: "small", shadow: false }),
  ]);
  const handle = component.value!;
  expect(handle.getBounds()).toBeNull();
  handle.focus();
  handle.maximize();
  expect(verbs).toEqual([]);
  expect(focuses).toHaveLength(0);
  bounds.value.x = 30;
  await nextTick();
  expect(changed).toHaveLength(0);
  event("open", '{"windowId":7}');
  handle.focus();
  expect(focuses).toHaveLength(1);
  handle.maximize();
  handle.toggleMaximize();
  handle.minimize();
  handle.restore();
  handle.unmaximize();
  event("maximize", '{"maximized":true,"minimized":false}');
  event("minimize", '{"maximized":true,"minimized":true}');
  event("restore", '{"maximized":true,"minimized":false}');
  event("unmaximize", '{"maximized":false,"minimized":false}');
  expect(snapshots).toEqual([
    [true, false],
    [true, true],
    [true, false],
    [false, false],
  ]);
  expect(handle.getBounds()).toEqual(bounds.value);
  event("move", JSON.stringify(bounds.value));
  expect(moves).toEqual([bounds.value]);
  expect(changed.at(-1)?.x).toBe(30);
  bounds.value = { x: 80, y: 50, width: 420, height: 250 };
  await nextTick();
  expect(changed.at(-1)).toMatchObject({
    x: 80,
    y: 50,
    width: 420,
    height: 250,
    activate: false,
    contentProtection: true,
  });
  expect(opened).toHaveLength(1);
  expect(closed).toHaveLength(0);
  app.unmount();
  handle.minimize();
  expect(verbs).toEqual(["maximize", "toggleMaximize", "minimize", "restore", "unmaximize"]);
  handle.focus();
  expect(handle.getBounds()).toBeNull();
  expect(focuses).toHaveLength(1);
  expect(closed).toHaveLength(1);
});
