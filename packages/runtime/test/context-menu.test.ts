import { expect, test } from "bun:test";
import { join } from "node:path";
import type { createContextMenu } from "../src/context-menu";
import { readTsSource } from "./ts-source";

class Row extends EventTarget {
  private attrs = new Map<string, string>();
  choices: Row[] = [];
  slider?: Row;

  constructor(
    readonly __skId: number,
    readonly parent?: Row,
  ) {
    super();
  }
  closest() {
    return this.parent ?? this;
  }
  querySelectorAll() {
    return this.choices;
  }
  querySelector() {
    return this.slider;
  }
  matches() {
    return false;
  }
  hasAttribute(key: string) {
    return this.attrs.has(key);
  }
  getAttribute(key: string) {
    return this.attrs.get(key) ?? null;
  }
  setAttribute(key: string, value: string) {
    this.attrs.set(key, value);
  }
  removeAttribute(key: string) {
    this.attrs.delete(key);
  }
  toggleAttribute(key: string, on: boolean) {
    if (on) this.setAttribute(key, "");
    else this.removeAttribute(key);
  }
}

function menuHost() {
  const document = Object.assign(new EventTarget(), { documentElement: new Row(1) });
  const opened: unknown[][] = [];
  const closed: unknown[][] = [];
  const styled: unknown[][] = [];
  const steps: unknown[][] = [];
  const active = new Row(2);
  const item = new Row(3, active);
  active.choices.push(item);
  const js = readTsSource(join(import.meta.dir, "../src/context-menu.ts")).replace(/^export\s+/gm, "");
  const create = new Function(
    "document",
    "globalThis",
    "requestAnimationFrame",
    "__sk_context_menu_open",
    "__sk_context_menu_close",
    "__sk_context_menu_style",
    "__sk_context_menu_range",
    "KeyboardEvent",
    js + "\nreturn createContextMenu;",
  )(
    document,
    {},
    () => {},
    (...args: unknown[]) => opened.push(args),
    (...args: unknown[]) => closed.push(args),
    (...args: unknown[]) => styled.push(args),
    (...args: unknown[]) => {
      steps.push(args);
      return true;
    },
    class extends Event {
      constructor(type: string, init: KeyboardEventInit) {
        super(type, init);
        Object.assign(this, { key: init.key, code: init.code, shiftKey: init.shiftKey });
      }
    },
  ) as typeof createContextMenu;
  const key = (key: string) => {
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key });
    document.dispatchEvent(event);
    return event.defaultPrevented;
  };
  return { create, active, item, opened, closed, styled, steps, key };
}

test("saved points retain their owner and context, and material changes reach an open host", () => {
  const { create, active, opened, styled } = menuHost();
  let backdrop: "acrylic" | "transparent" = "acrylic";
  let context: string | undefined;
  const menu = create<string>(
    () => ({ backdrop }),
    (_open, data) => {
      context = data;
    },
  );
  menu.attach(active as unknown as HTMLElement);
  menu.open({ x: 13, y: 29 }, "Notes");
  expect(opened[0]?.slice(0, 6)).toEqual([2, 1, 13, 29, false, "acrylic"]);
  expect(context).toBe("Notes");
  backdrop = "transparent";
  menu.refreshAppearance();
  menu.refreshAppearance();
  expect(styled).toEqual([[2, "transparent", "round", true]]);
  menu.open({ x: -1, y: 8, owner: new Row(9) as unknown as Element });
  expect(opened[1]?.slice(0, 4)).toEqual([2, 9, -1, 8]);
  menu.close();
});

test("a submenu that a sibling replaces is closed as replaced, and a plain close is not", () => {
  const { create, active, item, closed } = menuHost();
  const sibling = new Row(6, active);
  const top = create(
    () => ({}),
    () => {},
  );
  const first = create(
    () => ({}),
    () => {},
  );
  const second = create(
    () => ({}),
    () => {},
  );
  top.attach(active as unknown as HTMLElement);
  first.attach(new Row(4) as unknown as HTMLElement);
  second.attach(new Row(5) as unknown as HTMLElement);
  top.open({ x: 2, y: 2 });
  first.openSubmenu(item as unknown as Element, false);
  second.openSubmenu(sibling as unknown as Element, false);
  expect(closed).toEqual([[4, true]]);
  top.close();
  expect(closed).toEqual([
    [4, true],
    [5, false],
    [2, false],
  ]);
});

test("a point menu leaves idle activation keys to the owner and consumes navigation and selection", () => {
  const { create, active, item, key } = menuHost();
  let selected = 0;
  Object.assign(item, {
    click: () => {
      selected++;
    },
  });
  const menu = create(
    () => ({}),
    () => {},
  );
  menu.attach(active as unknown as HTMLElement);
  menu.open({ x: 2, y: 2 });
  for (const idle of ["Enter", " ", "ArrowRight", "ArrowLeft", "f"]) expect(key(idle)).toBe(false);
  expect(key("ArrowDown")).toBe(true);
  expect(item.hasAttribute("data-active")).toBe(true);
  expect(key("Enter")).toBe(true);
  expect(selected).toBe(1);
  expect(key("ArrowRight")).toBe(false);
  expect(key("Escape")).toBe(true);
  expect(key("ArrowDown")).toBe(false);
});

test("the active custom row can handle its own arrow before the native range gets it", () => {
  const { create, active, item, steps, key } = menuHost();
  item.setAttribute("data-sk-menu-row", "");
  item.slider = new Row(4, item);
  const menu = create(
    () => ({}),
    () => {},
  );
  menu.attach(active as unknown as HTMLElement);
  menu.open({ x: 2, y: 2 });
  expect(key("ArrowDown")).toBe(true);
  item.addEventListener("menukeydown", (e) => e.preventDefault(), { once: true });
  expect(key("ArrowRight")).toBe(true);
  expect(steps).toEqual([]);
  expect(key("ArrowRight")).toBe(true);
  expect(key("ArrowLeft")).toBe(true);
  expect(steps).toEqual([
    [4, true],
    [4, false],
  ]);
  menu.close();
});
