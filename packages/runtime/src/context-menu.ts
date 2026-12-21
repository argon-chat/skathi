import type { MirrorElement } from "./runtime/types";

export type SkMenuBackdrop = "acrylic" | "mica" | "mica-alt" | "transparent" | "none";
export type WindowCorner = "system" | "none" | "small" | "round";
export type SkMenuPlacement = "below" | "above";
export type SkMenuCloseReason =
  "select" | "escape" | "tab" | "outside" | "blur" | "close" | "reopen" | "replaced" | "parent";
/**
 * How a row crossed on the way to an open submenu decides whether the submenu stays. `"wedge"` (the default):
 * while the pointer is inside the region between the approach and the submenu. `"motion"`: while it moves
 * toward the submenu, and a fast vertical pass opens nothing until it stops. `"none"`: never.
 */
export type SkMenuAim = "wedge" | "motion" | "none";
export type SkMenuAnchor = Element | MouseEvent | { x: number; y: number; owner?: Element };

export interface SkMenuAppearance {
  backdrop?: SkMenuBackdrop | undefined;
  corner?: WindowCorner | undefined;
  shadow?: boolean | undefined;
}

type Appearance = { backdrop: SkMenuBackdrop; corner: WindowCorner; shadow: boolean };

export interface SkContextMenuHandle<T = unknown> {
  open(anchor: SkMenuAnchor, context?: T): void;
  close(): void;
}

export interface SkSubmenuHandle {
  open(options?: { keyboard?: boolean }): void;
  close(): void;
}

export interface SkMenuLevelOptions<T = unknown> {
  /** Read when the level opens and on `refresh()`; a submenu inherits what it leaves unset. */
  appearance?: () => SkMenuAppearance;
  /** For a level opened at an element. */
  placement?: () => SkMenuPlacement | undefined;
  /** Read when the top level opens; submenus inherit it. */
  aim?: () => SkMenuAim | undefined;
  /** Read when the top level opens; submenus inherit it. */
  debugAim?: () => boolean;
  /** The level opened, with the context given to `open()`. Render its root here. */
  onopen?: (context: T | undefined) => void;
  /** The level closed, whoever closed it. Called once per close, for the innermost level first. */
  onclose?: (reason: SkMenuCloseReason) => void;
}

/** One popup level of a menu, without markup. Call `close()` when its owner unmounts. */
export interface SkMenuLevel<T = unknown> {
  /** Opens as the top level, closing any open menu. Called from `onopen` or `onclose`, it waits for that change to end. */
  open(anchor: SkMenuAnchor, context?: T): void;
  /**
   * Opens as the submenu beside `trigger`, a row of an open level, in place of that level's other submenu.
   * `keyboard` makes its first row active. Does nothing outside an open level or when already open there.
   */
  openSubmenu(trigger: Element, options?: { keyboard?: boolean }): void;
  close(): void;
  readonly isOpen: boolean;
  /** The `role="menu"` element painted as this level, before or after it opens; null once it is removed. */
  attach(root: HTMLElement | null): void;
  /** Applies the current `appearance()` to the open level and its submenus. */
  refresh(): void;
}

type Point = { x: number; y: number };
type Location = { anchor: MirrorElement; point?: Point };
const enum PointerAt {
  Trigger,
  Row,
  Gap,
  Reset,
  Settle,
}
type Level = {
  root: MirrorElement | null;
  nativeId: number;
  at: Location;
  style: Appearance;
  appearance: () => SkMenuAppearance;
  active: MirrorElement | null;
  pointer: Point | null;
  /** The element under `pointer` when a move last reached the level. */
  over: MirrorElement | null;
  parent: Level | undefined;
  debugAim: boolean;
  aim: SkMenuAim;
  keyboard: boolean;
  hide(reason: SkMenuCloseReason): void;
};
const levels: Level[] = [];
let updatingMenus = false;
const pendingOpens: (() => void)[] = [];

function updateMenus(update: () => void) {
  if (updatingMenus) return update();
  updatingMenus = true;
  const errors: unknown[] = [];
  try {
    let next: (() => void) | undefined = update;
    while (next) {
      try {
        next();
      } catch (error) {
        errors.push(error);
      }
      next = pendingOpens.shift();
    }
  } finally {
    updatingMenus = false;
  }
  if (errors.length === 1) throw errors[0];
  if (errors.length) throw new AggregateError(errors, "Menu callbacks failed");
}
const submenus = new WeakMap<MirrorElement, (options: { keyboard: boolean }) => void>();
const itemSelector = '[role="menuitem"], [role="menuitemcheckbox"], [role="menuitemradio"]';
const rowSelector = itemSelector + ", [data-sk-menu-row]";
let pendingHover: { level: Level; item: MirrorElement; timer: ReturnType<typeof setTimeout> } | undefined;
/** The wait for the pointer to rest over `level` while `child`, the submenu beside it, is held. */
let resting: { level: Level; child: Level; timer: ReturnType<typeof setTimeout> } | undefined;

/** Cancels the settle wait; with `from`, only when the levels from `from` on include its submenu. */
function cancelSettle(from?: number) {
  if (!resting) return;
  const child = levels.indexOf(resting.child);
  if (from !== undefined && child >= 0 && child < from) return;
  clearTimeout(resting.timer);
  resting = undefined;
}

function cancelHover(level?: Level) {
  if (!pendingHover || (level && pendingHover.level !== level)) return;
  clearTimeout(pendingHover.timer);
  pendingHover = undefined;
}

function setActive(level: Level, item: MirrorElement | null, keyboard = false) {
  item?.toggleAttribute("data-keyboard", keyboard);
  if (level.active === item) return;
  level.active?.removeAttribute("data-active");
  level.active?.removeAttribute("data-keyboard");
  level.active = item;
  if (item) {
    item.setAttribute("data-active", "");
    let id = item.getAttribute("id");
    if (!id) {
      id = "sk-menu-item-" + item.__skId;
      item.setAttribute("id", id);
    }
    level.root?.setAttribute("aria-activedescendant", id);
    if (keyboard)
      requestAnimationFrame(() => {
        if (level.active === item && item.isConnected) item.scrollIntoView({ block: "nearest" });
      });
  } else level.root?.removeAttribute("aria-activedescendant");
}

function items(level: Level): MirrorElement[] {
  const root = level.root;
  if (!root) return [];
  return Array.from(root.querySelectorAll(rowSelector)).filter(
    (item) =>
      item.closest('[role="menu"]') === root &&
      item.getAttribute("aria-disabled") !== "true" &&
      !item.hasAttribute("disabled") &&
      !item.hasAttribute("hidden"),
  );
}

/** `replaced`: a sibling opens in place of the level at `i`, so its window may stay until the new one draws. */
function closeFrom(i: number, reason: SkMenuCloseReason, replaced = false) {
  if (i < 0 || i >= levels.length) return;
  updateMenus(() => {
    cancelHover();
    cancelSettle(i);
    const first = levels[i];
    const errors: unknown[] = [];
    for (const level of levels.splice(i).reverse()) {
      if (level.nativeId) __sk_context_menu_close(level.nativeId, replaced && level === first);
      setActive(level, null);
      try {
        level.hide(level === first ? reason : "parent");
      } catch (error) {
        errors.push(error);
      }
    }
    if (!levels.length) listen(false);
    if (errors.length === 1) throw errors[0];
    if (errors.length) throw new AggregateError(errors, "Menu close callbacks failed");
  });
}

function element(value: unknown): MirrorElement | null {
  return typeof value === "object" && value !== null && "__skId" in value && "closest" in value
    ? (value as MirrorElement)
    : null;
}

function levelFor(el: MirrorElement | null): Level | undefined {
  const root = el?.closest('[role="menu"]');
  return root ? levels.find((level) => level.root === root) : undefined;
}

/** How long the open submenu stays for this move: 0 not at all, Infinity until the next move, else ms. */
function menuPointer(child: Level, p: Point | null, at: PointerAt, row?: MirrorElement | null): number {
  if (!child.nativeId || typeof __sk_context_menu_pointer !== "function") return 0;
  const held: unknown = __sk_context_menu_pointer(child.nativeId, p?.x ?? 0, p?.y ?? 0, at, row?.__skId ?? 0);
  return typeof held === "number" ? held : held ? Infinity : 0;
}

function highlight(e: Event) {
  const target = element(e.target);
  const level = levelFor(target);
  if (!level || level.root !== element(e.currentTarget)) return;
  const { clientX: x, clientY: y, movementX, movementY } = e as MouseEvent;
  // Showing or moving a native popup beneath a stationary pointer can send both events.
  if (level.active?.hasAttribute("data-keyboard") && (e.type === "mouseover" || (!movementX && !movementY))) return;
  // The mousemove after a mouseover comes at its point: not a second sample of the pointer's motion.
  if (level.pointer?.x === x && level.pointer.y === y && level.over === target) return;
  level.pointer = { x, y };
  level.over = target;
  if (level.parent) menuPointer(level, null, PointerAt.Reset);
  hover(level, target, false);
}

function hover(level: Level, target: MirrorElement | null, settle: boolean) {
  cancelSettle();
  const i = levels.indexOf(level);
  const child = levels[i + 1];
  const item = target?.closest(rowSelector);
  if (child) {
    if (item === child.at.anchor) {
      menuPointer(child, level.pointer, PointerAt.Trigger);
      setActive(level, item);
      return;
    }
    const at = settle ? PointerAt.Settle : item ? PointerAt.Row : PointerAt.Gap;
    const held = menuPointer(child, level.pointer, at, item);
    if (held > 0) {
      const p = level.pointer;
      if (held !== Infinity)
        resting = {
          level,
          child,
          timer: setTimeout(() => {
            resting = undefined;
            // By its point: a mousedown replaces the object, and the mousemove after it at that point is not passed on.
            const q = level.pointer;
            if (p && q?.x === p.x && q.y === p.y && target?.isConnected && levels[levels.indexOf(level) + 1] === child)
              hover(level, target, true);
          }, held),
        };
      return;
    }
  }
  if (!item) {
    cancelHover(level);
    return;
  }
  const enabled = item.getAttribute("aria-disabled") !== "true" && !item.hasAttribute("disabled");
  const open = enabled ? submenus.get(item) : undefined;
  setActive(level, enabled ? item : null);
  if (child) {
    closeFrom(i + 1, "replaced", !!open);
    if (levels.includes(level) && level.active === item) submenus.get(item)?.({ keyboard: false });
  } else if (!open) {
    cancelHover(level);
  } else if (pendingHover?.item !== item) {
    cancelHover();
    pendingHover = {
      level,
      item,
      timer: setTimeout(() => {
        pendingHover = undefined;
        if (level.active === item && item.isConnected) submenus.get(item)?.({ keyboard: false });
      }, 160),
    };
  }
}

function leave(e: Event) {
  const level = levelFor(element(e.currentTarget));
  if (!level) return;
  level.pointer = null;
  cancelHover(level);
}

function pointerDown(e: Event) {
  const level = levelFor(element(e.target));
  if (!level) return closeFrom(0, "outside");
  const { clientX: x, clientY: y } = e as MouseEvent;
  level.pointer = { x, y };
}

function keydown(event: Event) {
  const e = event as KeyboardEvent;
  const level = levels[levels.length - 1];
  if (!level || e.defaultPrevented || e.altKey || e.metaKey || e.ctrlKey) return;
  if (e.key === "Tab") {
    closeFrom(0, "tab");
    return;
  }
  const choices = items(level);
  const index = level.active ? choices.indexOf(level.active) : -1;
  if (
    index >= 0 &&
    level.active?.hasAttribute("data-sk-menu-row") &&
    (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "Enter" || e.key === " ")
  ) {
    // The owner retains native focus. Give the highlighted control its own cancelable key event.
    const row = level.active;
    let handled =
      !row.dispatchEvent(
        new KeyboardEvent("menukeydown", {
          key: e.key,
          code: e.code,
          shiftKey: e.shiftKey,
          repeat: e.repeat,
          cancelable: true,
        }),
      ) || !levels.includes(level);
    if (!handled && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      const selector = 'input[type="range"]';
      const slider = row.matches(selector) ? row : row.querySelector(selector);
      if (slider) handled = __sk_context_menu_range(slider.__skId, e.key === "ArrowRight");
    }
    if (handled) {
      e.preventDefault();
      e.stopImmediatePropagation();
      return;
    }
  }
  let next: MirrorElement | undefined;
  switch (e.key) {
    case "ArrowDown":
      next = choices[(index + 1) % choices.length];
      break;
    case "ArrowUp":
      next = choices[index <= 0 ? choices.length - 1 : index - 1];
      break;
    case "Home":
      next = choices[0];
      break;
    case "End":
      next = choices[choices.length - 1];
      break;
    case "Escape":
      closeFrom(levels.length - 1, "escape");
      break;
    case "ArrowLeft":
      if (levels.length === 1) return;
      closeFrom(levels.length - 1, "escape");
      break;
    case "ArrowRight": {
      const open = level.active && submenus.get(level.active);
      if (!open) return;
      open({ keyboard: true });
      break;
    }
    case "Enter":
    case " ": {
      if (index < 0 || !level.active) return;
      if (level.active.hasAttribute("data-sk-menu-row") && !level.active.matches(itemSelector)) return;
      const submenu = submenus.get(level.active);
      if (submenu) submenu({ keyboard: true });
      else level.active.click();
      break;
    }
    default:
      return;
  }
  cancelHover();
  for (const entry of levels) {
    if (entry.parent) menuPointer(entry, null, PointerAt.Reset);
    entry.pointer = null;
  }
  if (next) setActive(level, next, true);
  e.preventDefault();
  e.stopImmediatePropagation();
}

function listen(on: boolean) {
  if (on) {
    Object.assign(globalThis, { __sk_context_menu_dismiss: dismiss });
    document.addEventListener("keydown", keydown, true);
    document.addEventListener("mousedown", pointerDown, true);
  } else {
    document.removeEventListener("keydown", keydown, true);
    document.removeEventListener("mousedown", pointerDown, true);
  }
}

function location(from: SkMenuAnchor): Location | null {
  if (!("button" in from)) {
    const anchor = element(from);
    if (anchor) return { anchor };
    if (!("x" in from && "y" in from) || !Number.isFinite(from.x) || !Number.isFinite(from.y)) return null;
    const owner = element(from.owner ?? document.documentElement);
    return owner ? { anchor: owner, point: { x: from.x, y: from.y } } : null;
  }
  const anchor = element(from.button === 2 ? from.currentTarget : from.target) ?? element(from.target);
  if (!anchor) return null;
  from.preventDefault();
  return from.button === 2 ? { anchor, point: { x: from.clientX, y: from.clientY } } : { anchor };
}

function resolveStyle(props: SkMenuAppearance, parent?: Level): Appearance {
  return {
    backdrop: props.backdrop ?? parent?.style.backdrop ?? "acrylic",
    corner: props.corner ?? parent?.style.corner ?? "round",
    shadow: props.shadow ?? parent?.style.shadow ?? true,
  };
}

/** The level `SkContextMenu` and `SkSubmenu` are built on, for menus whose rows or panels they cannot express. */
export function createMenuLevel<T = unknown>(options: SkMenuLevelOptions<T> = {}): SkMenuLevel<T> {
  const appearance = () => options.appearance?.() ?? {};
  let root: MirrorElement | null = null;
  let level: Level | null = null;

  function present() {
    if (!root || !level || !levels.includes(level)) return;
    if (!level.nativeId) return show(root, level);
    if (level.root === root) return;
    const shown = level;
    const next = root;
    const { nativeId } = shown;
    setActive(shown, null);
    shown.pointer = shown.over = null;
    shown.root = next;
    // One update: a submenu that a callback opens waits for the new window.
    updateMenus(() => {
      try {
        // Their triggers and their windows' owner go with the old root.
        closeFrom(levels.indexOf(shown) + 1, "close");
      } finally {
        replaceWindow(shown, next, nativeId);
      }
    });
  }

  function replaceWindow(shown: Level, next: MirrorElement, nativeId: number) {
    // A close callback may have closed the level or attached another root.
    if (level !== shown || shown.root !== next || shown.nativeId !== nativeId) return;
    __sk_context_menu_close(nativeId, false);
    if (root) return show(root, shown);
    shown.root = null;
    shown.nativeId = 0;
  }

  function show(root: MirrorElement, level: Level) {
    level.root = root;
    level.nativeId = root.__skId;
    const { anchor, point } = level.at;
    __sk_context_menu_open(
      root.__skId,
      anchor.__skId,
      point?.x,
      point?.y,
      !!level.parent,
      level.style.backdrop,
      level.parent?.nativeId ?? 0,
      level.debugAim,
      options.placement?.() === "above",
      level.style.corner,
      level.style.shadow,
      level.aim,
    );
    if (level.parent?.pointer && !level.keyboard) menuPointer(level, level.parent.pointer, PointerAt.Trigger);
    if (level.keyboard) setActive(level, items(level)[0] ?? null, true);
  }

  function close() {
    if (level) closeFrom(levels.indexOf(level), "close");
  }

  function start(at: Location, context: T | undefined, parent: Level | undefined, keyboard: boolean) {
    const open = () => startNow(at, context, parent, keyboard);
    // A close callback may reopen its root while old ancestors still need teardown.
    if (updatingMenus) pendingOpens.push(open);
    else updateMenus(open);
  }

  function startNow(at: Location, context: T | undefined, parent: Level | undefined, keyboard: boolean) {
    // Callbacks run before a queued open and while other levels close: they may take the parent or its trigger away.
    const orphaned = () => parent && (!levels.includes(parent) || levelFor(at.anchor) !== parent);
    if (orphaned()) return;
    if (parent && level) {
      const own = levels.indexOf(level);
      if (own >= 0 && (own <= levels.indexOf(parent) || level.at.anchor === at.anchor)) return;
    }
    closeFrom(parent ? levels.indexOf(parent) + 1 : 0, parent ? "replaced" : "reopen", !!parent);
    if (orphaned()) return;
    if (!levels.length) listen(true);
    if (parent) setActive(parent, at.anchor, keyboard);
    level = {
      root,
      nativeId: 0,
      at,
      active: null,
      pointer: null,
      over: null,
      parent,
      debugAim: parent?.debugAim ?? options.debugAim?.() ?? false,
      aim: parent?.aim ?? options.aim?.() ?? "wedge",
      keyboard,
      style: resolveStyle(appearance(), parent),
      appearance,
      hide(reason) {
        level = null;
        options.onclose?.(reason);
      },
    };
    levels.push(level);
    try {
      options.onopen?.(context);
    } finally {
      present();
    }
  }

  return {
    refresh() {
      const props = appearance();
      const own = level ? levels.indexOf(level) : -1;
      if (own < 0) return;
      for (const entry of levels.slice(own)) {
        const style = resolveStyle(entry === level ? props : entry.appearance(), entry.parent);
        const previous = entry.style;
        entry.style = style;
        if (
          entry.nativeId &&
          (style.backdrop !== previous.backdrop || style.corner !== previous.corner || style.shadow !== previous.shadow)
        ) {
          __sk_context_menu_style(entry.nativeId, style.backdrop, style.corner, style.shadow);
        }
      }
    },
    get isOpen() {
      return level !== null;
    },
    open(from, context) {
      const at = location(from);
      if (at) start(at, context, undefined, !at.point);
    },
    openSubmenu(trigger, { keyboard = false } = {}) {
      const anchor = element(trigger);
      const parent = levelFor(anchor);
      if (anchor && parent) start({ anchor }, undefined, parent, keyboard);
    },
    close,
    attach(node) {
      const el = element(node);
      if (el === root) return;
      root?.removeEventListener("mouseover", highlight);
      root?.removeEventListener("mousemove", highlight);
      root?.removeEventListener("mouseleave", leave);
      root = el;
      if (root) {
        root.addEventListener("mouseover", highlight);
        root.addEventListener("mousemove", highlight);
        root.addEventListener("mouseleave", leave);
        present();
      }
    },
  };
}

/**
 * Makes `row` a submenu trigger: a resting hover, Right, Enter and Space call `open`. A click is the row's own to handle.
 * Returns the unbinding.
 */
export function bindSubmenuTrigger(row: HTMLElement, open: (options: { keyboard: boolean }) => void): () => void {
  const trigger = element(row);
  if (trigger) submenus.set(trigger, open);
  return () => {
    if (trigger && submenus.get(trigger) === open) submenus.delete(trigger);
  };
}

/** For a row's click handler: runs `select` and closes the whole menu, unless `disabled`. */
export function selectMenuItem(e: MouseEvent, disabled: boolean, select: () => void) {
  if (disabled) return;
  const item = element(e.currentTarget);
  if (!levelFor(item)) return;
  const current = levels[0];
  try {
    select();
  } finally {
    if (levels[0] === current) closeFrom(0, "select");
  }
}

function dismiss(root: number, reason: SkMenuCloseReason = "outside") {
  closeFrom(
    levels.findIndex((level) => level.nativeId === root),
    reason,
  );
}
