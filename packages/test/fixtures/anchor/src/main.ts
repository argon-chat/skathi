import { createApp, defineComponent, h, shallowRef, type VNode } from "@skathi-native/runtime";
import "./anchor.css";

/** `[id, style, ...children]`; every box is a `<div>`. */
type Box = [id: string, style: string, ...children: Box[]];

const tree = shallowRef<Box[]>([]);

const test = {
  show(boxes: Box[]) {
    tree.value = boxes;
  },
  /** Appends to the styles of boxes by id. */
  change(changes: [string, string][]) {
    const edit = ([id, style, ...children]: Box): Box => {
      const added = changes.filter(([to]) => to === id).map(([, more]) => `; ${more}`);
      return [id, style + added.join(""), ...children.map(edit)];
    };
    tree.value = tree.value.map(edit);
  },
};
(globalThis as { __SK_TEST_ANCHOR__?: typeof test }).__SK_TEST_ANCHOR__ = test;

const box = ([id, style, ...children]: Box): VNode => h("div", { id, style, key: id }, children.map(box));

const Root = defineComponent({
  setup: () => () => h("div", { id: "root" }, tree.value.map(box)),
});

createApp(Root).mount();
