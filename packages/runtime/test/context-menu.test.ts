import { expect, jest, test } from "bun:test";
import { join } from "node:path";
import type {
  bindSubmenuTrigger,
  createMenuLevel,
  selectMenuItem,
  SkMenuAim,
  SkMenuAppearance,
  SkMenuCloseReason,
  SkMenuPlacement,
} from "../src/context-menu";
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
    js + "\nreturn { level: createMenuLevel, bind: bindSubmenuTrigger, select: selectMenuItem };",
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
  ) as { level: typeof createMenuLevel; bind: typeof bindSubmenuTrigger; select: typeof selectMenuItem };
  const create = <T>(
    appearance: () => SkMenuAppearance,
    show: (open: boolean, context?: T, reason?: SkMenuCloseReason) => void,
    debugAim: () => boolean = () => false,
    placement: () => SkMenuPlacement | undefined = () => undefined,
    aim: () => SkMenuAim | undefined = () => undefined,
  ) => {
    const level = api.level<T>({
      appearance,
      placement,
      aim,
      debugAim,
      onopen: (context) => show(true, context),
      onclose: (reason) => show(false, undefined, reason),
    });
    return {
      ...level,
      refreshAppearance: level.refresh,
      openSubmenu: (trigger: Element, keyboard: boolean) => level.openSubmenu(trigger, { keyboard }),
    };
  };
  const key = (key: string) => {
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key });
    document.dispatchEvent(event);
    return event.defaultPrevented;
  };
  return { ...api, create, bridge, active, item, opened, closed, styled, steps, key, document };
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

function eventLevels(h: ReturnType<typeof menuHost>) {
  const events: string[] = [];
  const level = (name: string, root?: Row) => {
    const menu = h.level<string>({
      onopen: (context) => events.push(`${name} open${context ? " " + context : ""}`),
      onclose: (reason) => events.push(`${name} ${reason}`),
    });
    if (root) menu.attach(root as unknown as HTMLElement);
    return menu;
  };
  return { events, level };
}
const el = (row: Row) => row as unknown as HTMLElement;

test("a level without options opens, and shows its window once it is both open and attached", () => {
  const h = menuHost();
  const menu = h.level();
  expect(menu.isOpen).toBe(false);
  menu.open({ x: 1, y: 2 });
  expect(menu.isOpen).toBe(true);
  expect(h.opened).toEqual([]);
  menu.attach(el(h.active));
  expect(h.opened).toEqual([[2, 1, 1, 2, false, "acrylic", 0, false, false, "round", true, "wedge"]]);
  menu.close();
  menu.close();
  expect(menu.isOpen).toBe(false);
  expect(h.closed).toEqual([[2, false]]);
  menu.attach(null);
  menu.open({ x: 3, y: 4 });
  expect(h.opened).toHaveLength(1);
  menu.close();
  expect(h.closed).toHaveLength(1);
});

test("a new root for an open level takes the place of the old one's window", () => {
  const h = menuHost();
  const menu = h.level();
  menu.attach(el(h.active));
  menu.open({ x: 1, y: 2 });
  menu.attach(null);
  menu.attach(el(new Row(4)));
  expect(h.closed).toEqual([[2, false]]);
  expect(h.opened.map(([root]) => root)).toEqual([2, 4]);
  menu.close();
  expect(h.closed).toEqual([
    [2, false],
    [4, false],
  ]);
});

test("moving a level reports each close and open in order, with the context", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const sub = level("sub", new Row(4));
  top.open({ x: 1, y: 1 }, "Notes");
  sub.openSubmenu(el(h.item), { keyboard: true });
  top.open({ x: 2, y: 2 }, "Draft");
  expect(events).toEqual(["top open Notes", "sub open", "sub parent", "top reopen", "top open Draft"]);
  expect([top.isOpen, sub.isOpen]).toEqual([true, false]);
  top.close();
});

test("a submenu's keyboard flag decides whether its first row is active", () => {
  const h = menuHost();
  const root = new Row(4);
  const first = new Row(5, root);
  root.choices.push(first);
  const top = h.level();
  const sub = h.level();
  top.attach(el(h.active));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item), { keyboard: true });
  sub.attach(el(root));
  expect(first.hasAttribute("data-keyboard")).toBe(true);
  expect(h.item.hasAttribute("data-active")).toBe(true);
  sub.close();
  sub.openSubmenu(el(h.item));
  expect(sub.isOpen).toBe(true);
  expect(first.hasAttribute("data-active")).toBe(false);
  top.close();
});

test("opening a submenu outside an open level, where it is already open, or in itself does nothing", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const root = new Row(4);
  const sub = level("sub", root);
  sub.openSubmenu(el(h.item));
  expect(sub.isOpen).toBe(false);
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(new Row(9)));
  sub.openSubmenu(el(h.item));
  sub.openSubmenu(el(h.item), { keyboard: true });
  sub.openSubmenu(el(new Row(5, root)));
  top.openSubmenu(el(new Row(5, root)));
  expect(events).toEqual(["top open", "sub open"]);
  sub.openSubmenu(el(new Row(6, h.active)));
  expect(events.slice(2)).toEqual(["sub replaced", "sub open"]);
  top.close();
  expect(events.slice(4)).toEqual(["sub parent", "top close"]);
});

test("a level closed from its own open callback shows no window and reports one close", () => {
  const h = menuHost();
  const reasons: string[] = [];
  const menu = h.level({ onopen: () => menu.close(), onclose: (reason) => reasons.push(reason) });
  menu.attach(el(h.active));
  menu.open({ x: 1, y: 1 });
  expect(menu.isOpen).toBe(false);
  expect(reasons).toEqual(["close"]);
  expect(h.opened).toEqual([]);
});

test("a throwing open callback still shows the level's window", () => {
  const h = menuHost();
  const failure = new Error("open callback");
  const menu = h.level({
    onopen: () => {
      throw failure;
    },
  });
  menu.attach(el(h.active));
  expect(() => menu.open({ x: 1, y: 1 })).toThrow(failure);
  expect(menu.isOpen).toBe(true);
  expect(h.opened).toHaveLength(1);
  menu.close();
});

test("close callbacks that close and refresh other levels leave every level one event", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const sub = h.level({
    onclose(reason) {
      events.push("sub " + reason);
      top.close();
      top.refresh();
      sub.close();
    },
  });
  sub.attach(el(new Row(4)));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  top.close();
  expect(events).toEqual(["top open", "sub parent", "top close"]);
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  sub.close();
  expect(events.slice(3)).toEqual(["top open", "sub close", "top close"]);
});

test("a bound row opens its submenu by keyboard and by a resting hover until it is unbound", () => {
  const h = menuHost();
  const top = h.level();
  const calls: boolean[] = [];
  Object.assign(h.item, { isConnected: true, closest: () => h.active });
  const target = Object.assign(new Row(7, h.active), {
    closest: (q: string) => (q === '[role="menu"]' ? h.active : h.item),
  });
  let x = 0;
  const hover = () => {
    const event = new Event("mousemove");
    Object.defineProperties(event, {
      target: { value: target },
      clientX: { value: ++x },
      clientY: { value: 1 },
      movementX: { value: 1 },
    });
    h.active.dispatchEvent(event);
  };
  const stale = h.bind(el(h.item), () => calls.push(false));
  const unbind = h.bind(el(h.item), ({ keyboard }) => calls.push(keyboard));
  stale();
  jest.useFakeTimers();
  try {
    top.attach(el(h.active));
    top.open({ x: 1, y: 1 });
    expect(h.key("ArrowDown")).toBe(true);
    expect(h.key("ArrowRight")).toBe(true);
    expect(calls).toEqual([true]);
    hover();
    jest.advanceTimersByTime(160);
    expect(calls).toEqual([true, false]);
    hover();
    unbind();
    jest.advanceTimersByTime(160);
    expect(h.key("ArrowRight")).toBe(false);
    expect(calls).toEqual([true, false]);
  } finally {
    jest.useRealTimers();
    top.close();
  }
});

test("a close callback that closes the parent keeps the replacing submenu from opening", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const first = h.level({ onclose: () => top.close() });
  const second = level("second", new Row(5));
  first.attach(el(new Row(4)));
  top.open({ x: 1, y: 1 });
  first.openSubmenu(el(h.item));
  second.openSubmenu(el(new Row(6, h.active)));
  expect([top.isOpen, second.isOpen]).toEqual([false, false]);
  expect(events).toEqual(["top open", "top close"]);
  expect(h.key("Escape")).toBe(false);
});

test("a submenu does not open once a close callback took its trigger out of the parent", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const sibling = new Row(6, h.active);
  const first = h.level({
    onclose: () => {
      sibling.closest = () => sibling;
    },
  });
  const second = level("second", new Row(5));
  first.attach(el(new Row(4)));
  top.open({ x: 1, y: 1 });
  first.openSubmenu(el(h.item));
  second.openSubmenu(el(sibling));
  expect([top.isOpen, second.isOpen]).toEqual([true, false]);
  expect(events).toEqual(["top open"]);
  top.close();
});

test("a hovered row is not asked for its submenu once the replaced one's close callback closed the menu", () => {
  const h = menuHost();
  const top = h.level();
  const sub = h.level({ onclose: () => top.close() });
  let asked = 0;
  const sibling = new Row(6, h.active);
  h.bind(el(sibling), () => asked++);
  top.attach(el(h.active));
  sub.attach(el(new Row(4)));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  const target = Object.assign(new Row(7, h.active), {
    closest: (query: string) => (query === '[role="menu"]' ? h.active : sibling),
  });
  const event = new Event("mousemove");
  Object.defineProperties(event, {
    target: { value: target },
    clientX: { value: 1 },
    clientY: { value: 1 },
    movementX: { value: 1 },
  });
  h.active.dispatchEvent(event);
  expect(top.isOpen).toBe(false);
  expect(asked).toBe(0);
});

test("a row's own key handler that closes its level takes the key", () => {
  const h = menuStack();
  h.childItem.setAttribute("data-sk-menu-row", "");
  h.inner.close();
  expect(h.key("Home")).toBe(true);
  h.childItem.addEventListener("menukeydown", () => h.child.close());
  h.childItem.slider = new Row(9, h.childItem);
  expect(h.key("ArrowLeft")).toBe(true);
  expect(h.steps).toEqual([]);
  expect(h.events.slice(1)).toEqual([["child", "close"]]);
  h.top.close();
});

test("a root attached in the open callback, or attached again, opens one window; a move opens another", () => {
  const h = menuHost();
  const menu = h.level({ onopen: () => menu.attach(el(h.active)) });
  menu.open({ x: 1, y: 1 });
  expect(h.opened).toHaveLength(1);
  h.key("ArrowDown");
  menu.attach(null);
  menu.attach(el(h.active));
  expect(h.opened).toHaveLength(1);
  expect(h.item.hasAttribute("data-active")).toBe(true);
  menu.open({ x: 2, y: 2 });
  expect(h.opened).toHaveLength(2);
  menu.close();
});

test("a new root for an open parent closes its submenus first and starts without an active row", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const inner = level("inner", new Row(6));
  const subRoot = new Row(4);
  const sub = h.level({
    onclose(reason) {
      events.push("sub " + reason);
      sub.openSubmenu(el(h.item));
    },
  });
  sub.attach(el(subRoot));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  inner.openSubmenu(el(new Row(5, subRoot)));
  const next = new Row(7);
  const row = new Row(8, next);
  next.choices.push(row);
  top.attach(null);
  top.attach(el(next));
  expect(events).toEqual(["top open", "inner open", "inner parent", "sub close"]);
  expect([top.isOpen, sub.isOpen]).toEqual([true, false]);
  expect(h.closed).toEqual([
    [6, false],
    [4, false],
    [2, false],
  ]);
  expect(h.opened.at(-1)?.slice(0, 4)).toEqual([7, 1, 1, 1]);
  expect(h.item.hasAttribute("data-active")).toBe(false);
  expect(h.key("ArrowDown")).toBe(true);
  expect(row.hasAttribute("data-active")).toBe(true);
  top.close();
});

test("callbacks run by a root replacement can close, move, replace again or throw", () => {
  const next = () => el(new Row(7));
  const failure = new Error("close callback");
  const cases: [string, (top: ReturnType<ReturnType<typeof menuHost>["level"]>) => void, unknown[], boolean][] = [
    ["close", (top) => top.close(), [2, 4], false],
    ["move", (top) => top.open({ x: 9, y: 9 }), [2, 4, 7, 7], true],
    ["replace", (top) => top.attach(el(new Row(8))), [2, 4, 8], true],
    [
      "throw",
      () => {
        throw failure;
      },
      [2, 4, 7],
      true,
    ],
  ];
  for (const [name, act, opened, open] of cases) {
    const h = menuHost();
    const top = h.level();
    const sub = h.level({ onclose: () => act(top) });
    top.attach(el(h.active));
    sub.attach(el(new Row(4)));
    top.open({ x: 1, y: 1 });
    sub.openSubmenu(el(h.item));
    if (name === "throw") expect(() => top.attach(next())).toThrow(failure);
    else top.attach(next());
    expect(h.opened.map(([root]) => root)).toEqual(opened);
    expect(top.isOpen).toBe(open);
    top.close();
    expect(new Set(h.closed.map(([root]) => root))).toEqual(new Set(opened));
  }
});

test("a row rebound while the pointer rests on it still opens its submenu", () => {
  const h = menuHost();
  const top = h.level();
  const calls: string[] = [];
  Object.assign(h.item, { isConnected: true, closest: () => h.active });
  const target = Object.assign(new Row(7, h.active), {
    closest: (query: string) => (query === '[role="menu"]' ? h.active : h.item),
  });
  const event = new Event("mousemove");
  Object.defineProperties(event, {
    target: { value: target },
    clientX: { value: 1 },
    clientY: { value: 1 },
    movementX: { value: 1 },
  });
  const unbind = h.bind(el(h.item), () => calls.push("first"));
  jest.useFakeTimers();
  try {
    top.attach(el(h.active));
    top.open({ x: 1, y: 1 });
    h.active.dispatchEvent(event);
    jest.advanceTimersByTime(80);
    unbind();
    h.bind(el(h.item), () => calls.push("second"));
    jest.advanceTimersByTime(80);
    expect(calls).toEqual(["second"]);
  } finally {
    jest.useRealTimers();
    top.close();
  }
});

test("a root attached to a level that is already closing leaves its parent open", () => {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const subRoot = new Row(4);
  const sub = level("sub", subRoot);
  const inner = h.level({ onclose: () => sub.attach(el(new Row(7))) });
  inner.attach(el(new Row(6)));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  inner.openSubmenu(el(new Row(5, subRoot)));
  sub.close();
  expect(events).toEqual(["top open", "sub open", "sub close"]);
  expect(top.isOpen).toBe(true);
  expect(h.opened.map(([root]) => root)).toEqual([2, 4, 6]);
  top.close();
});

/** An open level whose root is about to be replaced; `act` runs as its submenu closes for that. */
function replacement(act: (top: ReturnType<ReturnType<typeof menuHost>["level"]>, row: Row) => void) {
  const h = menuHost();
  const { events, level } = eventLevels(h);
  const top = level("top", h.active);
  const next = new Row(7);
  const row = new Row(8, next);
  const sub = h.level({
    onclose(reason) {
      events.push("sub " + reason);
      if (reason === "close") act(top, row);
    },
  });
  sub.attach(el(new Row(4)));
  top.open({ x: 1, y: 1 });
  sub.openSubmenu(el(h.item));
  return { ...h, events, level, top, next, row };
}

test("a submenu opened by a root replacement's close callback hangs from the new window", () => {
  let other: ReturnType<ReturnType<typeof menuHost>["level"]> | undefined;
  const h = replacement((_top, row) => other?.openSubmenu(el(row)));
  other = h.level("other", new Row(9));
  h.top.attach(el(h.next));
  expect(h.opened.map((args) => [args[0], args[6]])).toEqual([
    [2, 0],
    [4, 2],
    [7, 0],
    [9, 7],
  ]);
  expect(h.events).toEqual(["top open", "sub close", "other open"]);
  h.top.close();
  expect(h.events.slice(3)).toEqual(["other parent", "top close"]);
});

test("a level detached during its root replacement stays open and shows the next root", () => {
  for (const next of [7, 2, 11]) {
    const h = replacement((top) => top.attach(null));
    h.top.attach(el(h.next));
    expect(h.top.isOpen).toBe(true);
    expect(h.closed.at(-1)).toEqual([2, false]);
    expect(h.opened).toHaveLength(2);
    h.top.attach(el(next === 2 ? h.active : next === 7 ? h.next : new Row(next)));
    expect(h.opened.map(([root]) => root)).toEqual([2, 4, next]);
    h.top.close();
    expect(h.closed.at(-1)).toEqual([next, false]);
    expect(h.events).toEqual(["top open", "sub close", "top close"]);
  }
});

test("a root replacement's close callback can attach another root or the old one, close and move the level", () => {
  const another = new Row(11);
  const cases: [Parameters<typeof replacement>[0], unknown[], unknown[], string[]][] = [
    [(top) => top.attach(el(another)), [2, 4, 11], [4, 2], []],
    [(top) => top.close(), [2, 4], [4, 2], ["top close"]],
    [(top) => top.open({ x: 9, y: 9 }), [2, 4, 7, 7], [4, 2, 7], ["top reopen", "top open"]],
  ];
  for (const [act, opened, closed, events] of cases) {
    const h = replacement(act);
    h.top.attach(el(h.next));
    expect(h.opened.map(([root]) => root)).toEqual(opened);
    expect(h.closed.map(([root]) => root)).toEqual(closed);
    expect(h.events).toEqual(["top open", "sub close", ...events]);
    h.top.close();
  }
  const h: ReturnType<typeof replacement> = replacement((top) => top.attach(el(h.active)));
  h.top.attach(el(h.next));
  expect(h.opened.map(([root]) => root)).toEqual([2, 4, 2]);
  expect(h.closed.map(([root]) => root)).toEqual([4, 2]);
  h.top.close();
});
