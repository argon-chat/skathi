import { expect, jest, test } from "bun:test";
import { join } from "node:path";
import type { createContextMenu, selectMenuItem, SkMenuCloseReason } from "../src/context-menu";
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
  const bridge: { __sk_context_menu_dismiss?: (root: number, reason?: SkMenuCloseReason) => void } = {};
  const api = new Function(
    "document",
    "globalThis",
    "requestAnimationFrame",
    "__sk_context_menu_open",
    "__sk_context_menu_close",
    "__sk_context_menu_style",
    "__sk_context_menu_range",
    "KeyboardEvent",
    js + "\nreturn { create: createContextMenu, select: selectMenuItem };",
  )(
    document,
    bridge,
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
  ) as { create: typeof createContextMenu; select: typeof selectMenuItem };
  const key = (key: string) => {
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key });
    document.dispatchEvent(event);
    return event.defaultPrevented;
  };
  return { ...api, bridge, active, item, opened, closed, styled, steps, key, document };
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

test("the aim policy reaches the host, defaults to the wedge, and a submenu inherits it", () => {
  const { create, active, item, opened } = menuHost();
  const top = create(
    () => ({}),
    () => {},
    undefined,
    undefined,
    () => "motion",
  );
  const sub = create(
    () => ({}),
    () => {},
  );
  top.attach(active as unknown as HTMLElement);
  sub.attach(new Row(4) as unknown as HTMLElement);
  top.open({ x: 2, y: 2 });
  sub.openSubmenu(item as unknown as Element, false);
  expect(opened.map((args) => [args[0], args[11]])).toEqual([
    [2, "motion"],
    [4, "motion"],
  ]);
  top.close();
  const plain = create(
    () => ({}),
    () => {},
  );
  plain.open({ x: 2, y: 2 });
  plain.attach(new Row(5) as unknown as HTMLElement);
  expect(opened.at(-1)?.[11]).toBe("wedge");
  plain.close();
});

test("a held submenu is asked again once the pointer rests, and a move re-arms the wait", () => {
  const { create, active, item } = menuHost();
  const calls: number[] = [];
  let answer = 60;
  const host = globalThis as { __sk_context_menu_pointer?: (...args: number[]) => number };
  host.__sk_context_menu_pointer = (_root, _x, _y, at) => {
    calls.push(at ?? -1);
    return at === 4 ? 0 : answer;
  };
  let subOpen = false;
  const top = create(
    () => ({}),
    () => {},
  );
  const sub = create(
    () => ({}),
    (open) => {
      subOpen = open;
    },
  );
  const other = Object.assign(new Row(6, active), { isConnected: true });
  const move = (x: number) => {
    const event = new Event("mousemove");
    Object.defineProperties(event, {
      target: { value: other },
      clientX: { value: x },
      clientY: { value: 40 },
      movementX: { value: 1 },
      movementY: { value: 1 },
    });
    active.dispatchEvent(event);
  };
  jest.useFakeTimers();
  try {
    top.attach(active as unknown as HTMLElement);
    sub.attach(new Row(4) as unknown as HTMLElement);
    top.open({ x: 2, y: 2 });
    sub.openSubmenu(item as unknown as Element, false);
    move(10);
    jest.advanceTimersByTime(30);
    move(11);
    // The second move re-armed the wait: just before its deadline nothing is asked.
    jest.advanceTimersByTime(59);
    expect(calls).toEqual([1, 1]);
    expect(subOpen).toBe(true);
    jest.advanceTimersByTime(1);
    expect(calls).toEqual([1, 1, 4]);
    expect(subOpen).toBe(false);
    answer = Infinity;
    sub.openSubmenu(item as unknown as Element, false);
    move(12);
    // Held until the next move: long past any finite wait, nothing is asked.
    jest.advanceTimersByTime(1000);
    expect(calls).toEqual([1, 1, 4, 0, 1]);
    expect(subOpen).toBe(true);
  } finally {
    jest.useRealTimers();
    delete host.__sk_context_menu_pointer;
    top.close();
  }
});

test("closing a deeper submenu keeps the wait of the level above", () => {
  const { create, active, item } = menuHost();
  const calls: number[] = [];
  const host = globalThis as { __sk_context_menu_pointer?: (...args: number[]) => number };
  host.__sk_context_menu_pointer = (_root, _x, _y, at) => {
    calls.push(at ?? -1);
    return at === 4 ? 0 : 60;
  };
  let subOpen = false;
  const top = create(
    () => ({}),
    () => {},
  );
  const sub = create(
    () => ({}),
    (open) => {
      subOpen = open;
    },
  );
  const deeper = create(
    () => ({}),
    () => {},
  );
  const subRoot = new Row(4);
  const subItem = new Row(8, subRoot);
  subRoot.choices.push(subItem);
  const other = Object.assign(new Row(6, active), { isConnected: true });
  const event = new Event("mousemove");
  Object.defineProperties(event, {
    target: { value: other },
    clientX: { value: 10 },
    clientY: { value: 40 },
    movementX: { value: 1 },
    movementY: { value: 1 },
  });
  jest.useFakeTimers();
  try {
    top.attach(active as unknown as HTMLElement);
    sub.attach(subRoot as unknown as HTMLElement);
    deeper.attach(new Row(9) as unknown as HTMLElement);
    top.open({ x: 2, y: 2 });
    sub.openSubmenu(item as unknown as Element, false);
    deeper.openSubmenu(subItem as unknown as Element, false);
    active.dispatchEvent(event);
    expect(calls).toEqual([1]);
    deeper.close();
    expect(subOpen).toBe(true);
    // The pointer rests over the first level: its wait ends and the row takes over from the submenu.
    jest.advanceTimersByTime(60);
    expect(calls).toEqual([1, 4]);
    expect(subOpen).toBe(false);
  } finally {
    jest.useRealTimers();
    delete host.__sk_context_menu_pointer;
    top.close();
  }
});

test("a mouseover and the mousemove after it at the same point reach the aim as one move", () => {
  const { create, active, item } = menuHost();
  const calls: number[] = [];
  const host = globalThis as { __sk_context_menu_pointer?: (...args: number[]) => number };
  host.__sk_context_menu_pointer = (_root, _x, _y, at) => {
    calls.push(at ?? -1);
    return at === 4 ? 0 : 75;
  };
  let subOpen = false;
  const top = create(
    () => ({}),
    () => {},
  );
  const sub = create(
    () => ({}),
    (open) => {
      subOpen = open;
    },
  );
  const other = Object.assign(new Row(6, active), { isConnected: true });
  const pointer = (type: string, x: number, y: number) => {
    const event = new Event(type);
    Object.defineProperties(event, {
      target: { value: other },
      clientX: { value: x },
      clientY: { value: y },
      movementX: { value: 1 },
      movementY: { value: 1 },
    });
    active.dispatchEvent(event);
  };
  jest.useFakeTimers();
  try {
    top.attach(active as unknown as HTMLElement);
    sub.attach(new Row(4) as unknown as HTMLElement);
    top.open({ x: 2, y: 2 });
    sub.openSubmenu(item as unknown as Element, false);
    // The pointer crosses onto another row: the engine sends its mouseover, then a mousemove at that point.
    pointer("mouseover", 10, 40);
    jest.advanceTimersByTime(1);
    pointer("mousemove", 10, 40);
    expect(calls).toEqual([1]);
    // The wait runs from the crossing, not from the mousemove.
    jest.advanceTimersByTime(74);
    expect(calls).toEqual([1, 4]);
    expect(subOpen).toBe(false);
  } finally {
    jest.useRealTimers();
    delete host.__sk_context_menu_pointer;
    top.close();
  }
});

test("a mousedown at the resting point does not stop the wait for the rest", () => {
  const { create, active, item, document } = menuHost();
  const calls: number[] = [];
  const host = globalThis as { __sk_context_menu_pointer?: (...args: number[]) => number };
  host.__sk_context_menu_pointer = (_root, _x, _y, at) => {
    calls.push(at ?? -1);
    return at === 4 ? 0 : 75;
  };
  let subOpen = false;
  const top = create(
    () => ({}),
    () => {},
  );
  const sub = create(
    () => ({}),
    (open) => {
      subOpen = open;
    },
  );
  const other = Object.assign(new Row(6, active), { isConnected: true });
  const pointer = (on: EventTarget, type: string, x: number, y: number) => {
    const event = new Event(type);
    Object.defineProperties(event, {
      target: { value: other },
      clientX: { value: x },
      clientY: { value: y },
      movementX: { value: 1 },
      movementY: { value: 1 },
    });
    on.dispatchEvent(event);
  };
  jest.useFakeTimers();
  try {
    top.attach(active as unknown as HTMLElement);
    sub.attach(new Row(4) as unknown as HTMLElement);
    top.open({ x: 2, y: 2 });
    sub.openSubmenu(item as unknown as Element, false);
    pointer(active, "mouseover", 10, 40);
    jest.advanceTimersByTime(10);
    // A press where the pointer rests, then the engine's mousemove at that point.
    pointer(document, "mousedown", 10, 40);
    pointer(active, "mousemove", 10, 40);
    expect(calls).toEqual([1]);
    jest.advanceTimersByTime(65);
    expect(calls).toEqual([1, 4]);
    expect(subOpen).toBe(false);
  } finally {
    jest.useRealTimers();
    delete host.__sk_context_menu_pointer;
    top.close();
  }
});

function menuStack() {
  const host = menuHost();
  const events: [string, SkMenuCloseReason][] = [];
  const level = (name: string, root: Row) => {
    const menu = host.create(
      () => ({}),
      (open, _context, reason) => {
        if (!open && reason) events.push([name, reason]);
      },
    );
    menu.attach(root as unknown as HTMLElement);
    return menu;
  };
  const childRoot = new Row(4);
  const childItem = new Row(5, childRoot);
  childRoot.choices.push(childItem);
  const top = level("top", host.active);
  const child = level("child", childRoot);
  const inner = level("inner", new Row(6));
  top.open({ x: 2, y: 2 });
  child.openSubmenu(host.item as unknown as Element, false);
  inner.openSubmenu(childItem as unknown as Element, false);
  return { ...host, top, child, inner, childItem, events, level };
}

for (const reason of ["close", "tab", "outside", "blur", "select"] as const) {
  test(`${reason} closes descendants as parent, innermost first, exactly once`, () => {
    const h = menuStack();
    if (reason === "close") h.top.close();
    if (reason === "tab") expect(h.key("Tab")).toBe(false);
    if (reason === "outside") h.document.dispatchEvent(new Event("mousedown"));
    if (reason === "blur") h.bridge.__sk_context_menu_dismiss?.(2, "blur");
    if (reason === "select") {
      const event = { currentTarget: h.childItem };
      h.select(event as unknown as MouseEvent, false, () => {});
    }
    h.top.close();
    h.bridge.__sk_context_menu_dismiss?.(2, "outside");
    expect(h.events).toEqual([
      ["inner", "parent"],
      ["child", "parent"],
      ["top", reason],
    ]);
    expect(h.closed).toEqual([
      [6, false],
      [4, false],
      [2, false],
    ]);
  });
}

for (const key of ["Escape", "ArrowLeft"]) {
  test(`${key} closes only the innermost level and keeps the parent keyboard active`, () => {
    const h = menuStack();
    expect(h.key(key)).toBe(true);
    expect(h.events).toEqual([["inner", "escape"]]);
    expect(h.childItem.hasAttribute("data-active")).toBe(true);
    h.child.close();
    expect(h.events).toEqual([
      ["inner", "escape"],
      ["child", "close"],
    ]);
    h.top.close();
  });
}

test("reopening closes all old levels before the new open callback", () => {
  const h = menuStack();
  h.top.open({ x: 20, y: 30 });
  expect(h.events).toEqual([
    ["inner", "parent"],
    ["child", "parent"],
    ["top", "reopen"],
  ]);
  expect(h.opened.at(-1)?.slice(0, 4)).toEqual([2, 1, 20, 30]);
  h.top.close();
  expect(h.events.at(-1)).toEqual(["top", "close"]);
});

test("sibling replacement reports replaced only at the replaced level", () => {
  const h = menuStack();
  const sibling = h.level("sibling", new Row(7));
  sibling.openSubmenu(new Row(8, h.active) as unknown as Element, true);
  expect(h.events).toEqual([
    ["inner", "parent"],
    ["child", "replaced"],
  ]);
  expect(h.closed).toEqual([
    [6, false],
    [4, true],
  ]);
  h.top.close();
  expect(h.events.slice(2)).toEqual([
    ["sibling", "parent"],
    ["top", "close"],
  ]);
});

test("native dismissal starts at its root and missing causes fall back to outside", () => {
  const h = menuStack();
  h.bridge.__sk_context_menu_dismiss?.(4, "outside");
  expect(h.events).toEqual([
    ["inner", "parent"],
    ["child", "outside"],
  ]);
  h.bridge.__sk_context_menu_dismiss?.(2);
  expect(h.events.at(-1)).toEqual(["top", "outside"]);
  h.bridge.__sk_context_menu_dismiss?.(4, "blur");
  expect(h.events).toHaveLength(3);
});

test("disabled selection leaves the stack open, and selecting a new menu does not close it", () => {
  const h = menuStack();
  const event = { currentTarget: h.childItem } as unknown as MouseEvent;
  h.select(event, true, () => {
    throw new Error("disabled selection");
  });
  expect(h.events).toEqual([]);
  h.select(event, false, () => h.top.open({ x: 40, y: 50 }));
  expect(h.events.at(-1)).toEqual(["top", "reopen"]);
  expect(h.events).toHaveLength(3);
  h.top.close();
  expect(h.events.at(-1)).toEqual(["top", "close"]);
});

test("reopen reports its close before showing the level again synchronously", () => {
  const h = menuHost();
  const events: string[] = [];
  const menu = h.create(
    () => ({}),
    (open, _context, reason) => {
      events.push(open ? "open" : (reason ?? "missing"));
    },
  );
  menu.attach(h.active as unknown as HTMLElement);
  menu.open({ x: 1, y: 1 });
  menu.open({ x: 2, y: 2 });
  expect(events).toEqual(["open", "reopen", "open"]);
  menu.close();
});

test("a submenu close handler reopens its root after all old levels are hidden", () => {
  const h = menuHost();
  const visible: boolean[] = [];
  const top = h.create(
    () => ({}),
    (open) => visible.push(open),
  );
  const sub = h.create(
    () => ({}),
    (open) => {
      if (!open) top.open({ x: 40, y: 50 });
    },
  );
  top.attach(h.active as unknown as HTMLElement);
  sub.attach(new Row(4) as unknown as HTMLElement);
  top.open({ x: 1, y: 2 });
  sub.openSubmenu(h.item as unknown as Element, false);
  top.close();
  expect(visible).toEqual([true, false, true]);
  expect(h.opened.at(-1)?.slice(0, 4)).toEqual([2, 1, 40, 50]);
  top.close();
  expect(visible).toEqual([true, false, true, false]);
  expect(h.closed).toEqual([
    [4, false],
    [2, false],
    [2, false],
  ]);
  expect(h.key("Escape")).toBe(false);
});

test("throwing submenu callbacks still close ancestors and remove keyboard listeners", () => {
  const h = menuHost();
  const failure = new Error("submenu callback");
  const visible: boolean[] = [];
  const top = h.create(
    () => ({}),
    (open) => visible.push(open),
  );
  const sub = h.create(
    () => ({}),
    (open) => {
      if (!open) throw failure;
    },
  );
  top.attach(h.active as unknown as HTMLElement);
  sub.attach(new Row(4) as unknown as HTMLElement);
  top.open({ x: 1, y: 2 });
  sub.openSubmenu(h.item as unknown as Element, false);
  expect(() => top.close()).toThrow(failure);
  expect(visible).toEqual([true, false]);
  expect(h.closed).toEqual([
    [4, false],
    [2, false],
  ]);
  expect(h.key("Escape")).toBe(false);
  top.open({ x: 3, y: 4 });
  top.close();
  expect(visible).toEqual([true, false, true, false]);
});

test("a close handler opening during a root reopen cannot leave an orphaned level", () => {
  const h = menuHost();
  const visible: boolean[] = [];
  const top = h.create(
    () => ({}),
    (open) => visible.push(open),
  );
  const sub = h.create(
    () => ({}),
    (open) => {
      if (!open) top.open({ x: 40, y: 50 });
    },
  );
  top.attach(h.active as unknown as HTMLElement);
  sub.attach(new Row(4) as unknown as HTMLElement);
  top.open({ x: 1, y: 2 });
  sub.openSubmenu(h.item as unknown as Element, false);
  top.open({ x: 10, y: 20 });
  expect(h.opened.at(-1)?.slice(0, 4)).toEqual([2, 1, 40, 50]);
  top.close();
  expect(visible).toEqual([true, false, true, false, true, false]);
  expect(h.closed).toEqual([
    [4, false],
    [2, false],
    [2, false],
    [2, false],
  ]);
});
