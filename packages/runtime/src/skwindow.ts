// `<SkWindow>`'s host side, shared by the Vue component (skwindow-vue.ts) and the Svelte one (svelte/SkWindow.svelte):
// a second OS window that paints part of the app's tree.

import type { WindowCorner } from "./context-menu";

/** The container node `<SkWindow>` renders as the pop-out's root. Structural: importing runtime.ts's `MirrorElement` would be circular. */
export interface SkWindowTarget {
  readonly __skId: number;
}

export interface SkWindowBounds {
  x?: number;
  y?: number;
  width?: number;
  height?: number;
}

export interface SkWindowMetrics {
  width: number;
  height: number;
  scale: number;
}

export interface SkWindowShown extends SkWindowMetrics {
  firstFrameMs: number;
}

export interface SkWindowRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** `<SkWindow>`'s props, the same in Vue and Svelte; an absent one takes its default. */
export interface SkWindowOptions {
  /** The OS caption text. Default `"Skathi"`. Live: changing it renames the window. */
  title?: string | undefined;
  /** Where the window opens, CSS px; without `x`/`y`, centred on the main window's monitor. Live on Windows: a change moves or resizes the open window. */
  bounds?: SkWindowBounds | undefined;
  /** `"default"`: OS caption. `"hidden"`: the app paints its own `window-drag: move` region. Creation-time only. */
  chrome?: "default" | "hidden" | undefined;
  /** `mica` | `mica-alt` | `acrylic` | `transparent` | `none`. Default: the app's startup backdrop. Live. */
  backdrop?: string | undefined;
  /** A name, or a radius in CSS px that Windows 11 cuts the window to. */
  corner?: WindowCorner | number | undefined;
  shadow?: boolean | undefined;
  /** `HWND_TOPMOST`. Live. */
  alwaysOnTop?: boolean | undefined;
  maxWidth?: number | undefined;
  maxHeight?: number | undefined;
  aspectRatio?: number | undefined;
  opacity?: number | undefined;
  visibleOnAllWorkspaces?: boolean | undefined;
  trafficLightPosition?: { x: number; y: number } | undefined;
  /** Default true. Creation-time only. */
  resizable?: boolean | undefined;
  /** Open maximized if resizable. Creation-time only. */
  maximized?: boolean | undefined;
  /** Minimum client width, CSS px. Live. */
  minWidth?: number | undefined;
  /** Minimum client height, CSS px. Live. */
  minHeight?: number | undefined;
  /** `env(titlebar-area-height)` inside this window, for `chrome: "hidden"`. Default 32. Live. */
  titleBarHeight?: number | undefined;
  /** Take the keyboard on show? Default false: a palette that grabs focus steals the caret from the document. Live: read at each show. */
  activate?: boolean | undefined;
  /** Default true. Live. `false` keeps the window created and painted but hidden, so the first `true` is a frame, not a creation. */
  visible?: boolean | undefined;
  /** `"monitor"`: frameless, covers the whole monitor the main window is on (taskbar included); `bounds` ignored. Creation-time only. */
  cover?: "monitor" | undefined;
  /** Default true. `false`: owned by the main window: no taskbar button or Alt-Tab entry, stays above it. Creation-time only. */
  taskbar?: boolean | undefined;
  /** Keep the full image decode while shown here (no reduced copy for small draws). Live. */
  fullResolution?: boolean | undefined;
  /** Uses a local frame timer for this macOS window. Default false. Creation-time only. */
  lowLatencySurface?: boolean | undefined;
  /** The mouse passes THROUGH the whole window to whatever is under it. Live. */
  ignoreMouseEvents?: boolean | undefined;
  /** Default true. `false`: never activated, no taskbar or Alt-Tab entry, no keyboard. Creation-time only. */
  focusable?: boolean | undefined;
  /** Excluded from screen capture. Live. */
  contentProtection?: boolean | undefined;
  /** With `cover="monitor"`: monitor index; absent means the main window's. Live: a shown window moves. */
  monitor?: number | undefined;
}

/** What a pop-out reports: Vue's `@open`…`@hide`, Svelte's `onopen`…`onhide`. */
export interface SkWindowEvents {
  /** The OS window exists. Carries its window id, what devtools `--window` names. */
  open(windowId: number): void;
  /** The window closed: by the user or the OS, or because the component unmounts (then synchronously, before it does). */
  close(): void;
  /** The window could not be opened, so neither `open` nor `close` fires; the content paints in the main window again. */
  error(message: string): void;
  focus(): void;
  blur(): void;
  maximize(): void;
  unmaximize(): void;
  minimize(): void;
  restore(): void;
  resize(metrics: SkWindowMetrics): void;
  move(bounds: SkWindowRect): void;
  /** The window is on screen with its first frame drawn: once after it opens, and again after each hide. */
  show(shown: SkWindowShown): void;
  hide(): void;
}

/** A pop-out's window id and its own viewport in CSS px; `appWindow`, `innerWidth` and `matchMedia` keep meaning the main window. */
export interface SkWindowState extends SkWindowMetrics {
  windowId: number;
  maximized: boolean;
  minimized: boolean;
}

export interface SkWindowFocusOptions {
  /** Default true. `false`: only to the front of its level; the app is not activated and the keyboard stays where it is. */
  keyboard?: boolean | undefined;
}

/** The host side of one mounted `<SkWindow>`, shared by the Vue and Svelte components. */
export interface SkWindowPopout {
  /** The props as the host reads them. Reads every prop, so a reactive caller tracks them all. */
  options(): string;
  /** Opens the window painting `node`, once it is mounted. */
  open(node: SkWindowTarget): void;
  /** Sends the props if they changed since the last send; nothing before the window exists. */
  sync(): void;
  /** Closes the window while `node` still exists, reporting `close` if the window had opened. */
  close(): void;
  /** Where an element of the MAIN window is, in this window's CSS px relative to its root; null if either is unpainted. */
  mapFromMain(target: SkWindowTarget | null | undefined): SkWindowRect | null;
  focus(options?: SkWindowFocusOptions): void;
  minimize(): void;
  maximize(): void;
  unmaximize(): void;
  toggleMaximize(): void;
  restore(): void;
  getBounds(): SkWindowRect | null;
}

/** The public ref of a Vue SkWindow. */
export interface SkWindowRef
  extends Readonly<SkWindowState>, Omit<SkWindowPopout, "options" | "open" | "sync" | "close"> {
  readonly el: SkWindowTarget | null;
}

/** Props fixed at window creation; changing one on a live window advises and does nothing (close and re-open via `v-if` or a `:key`). */
const CREATION_TIME_ONLY = [
  "chrome",
  "resizable",
  "maximized",
  "cover",
  "taskbar",
  "focusable",
  "lowLatencySurface",
] as const;

/** Symbol prop marking a window's painted root: Vue's `for…in` skips symbols so it never reaches the host, yet `createElement` registers the element before its children mount. */
export const WINDOW_ROOT: unique symbol = Symbol("sk-window-root");

/** Painted roots of the mounted `<SkWindow>`s; a node under one belongs to that window's document. Empty without a pop-out. */
export const windowRoots = new Set<object>();
/** @internal A pop-out stopped receiving physical input. */
export const windowInputLoss = new Set<(root: SkWindowTarget, reason: "blur" | "hide" | "close") => void>();

/** Marks `node` as a pop-out's painted root until the returned function runs. */
export function registerWindowRoot(node: SkWindowTarget): () => void {
  windowRoots.add(node);
  return () => void windowRoots.delete(node);
}

const DEFAULTS = {
  title: "Skathi",
  chrome: "default",
  alwaysOnTop: false,
  resizable: true,
  titleBarHeight: 32,
  activate: false,
  visible: true,
  taskbar: true,
  fullResolution: false,
  ignoreMouseEvents: false,
  focusable: true,
  contentProtection: false,
} as const;

interface OpenOptions extends SkWindowBounds {
  title: string;
  chrome: string;
  backdrop?: string;
  corner?: WindowCorner | number;
  shadow?: boolean;
  alwaysOnTop: boolean;
  resizable: boolean;
  maximized: boolean;
  maxWidth?: number;
  maxHeight?: number;
  aspectRatio?: number;
  opacity?: number;
  visibleOnAllWorkspaces?: boolean;
  trafficLightPosition?: { x: number; y: number };
  minWidth?: number;
  minHeight?: number;
  titleBarHeight: number;
  activate: boolean;
  visible: boolean;
  cover?: string;
  taskbar: boolean;
  fullResolution: boolean;
  lowLatencySurface?: boolean;
  ignoreMouseEvents: boolean;
  focusable: boolean;
  contentProtection: boolean;
  monitor?: number;
}

export function createSkWindowPopout(
  props: () => SkWindowOptions,
  on: SkWindowEvents,
  state: SkWindowState,
): SkWindowPopout {
  let node: SkWindowTarget | null = null;
  let windowId = 0;
  let closed = false;
  let sent = "";

  const options = (): string => {
    const p = props();
    const o: OpenOptions = {
      ...(p.bounds ?? {}),
      title: p.title ?? DEFAULTS.title,
      chrome: p.chrome ?? DEFAULTS.chrome,
      alwaysOnTop: p.alwaysOnTop ?? DEFAULTS.alwaysOnTop,
      resizable: p.resizable ?? DEFAULTS.resizable,
      maximized: p.maximized ?? false,
      activate: p.activate ?? DEFAULTS.activate,
      titleBarHeight: p.titleBarHeight ?? DEFAULTS.titleBarHeight,
      visible: p.visible ?? DEFAULTS.visible,
      taskbar: p.taskbar ?? DEFAULTS.taskbar,
      fullResolution: p.fullResolution ?? DEFAULTS.fullResolution,
      ignoreMouseEvents: p.ignoreMouseEvents ?? DEFAULTS.ignoreMouseEvents,
      focusable: p.focusable ?? DEFAULTS.focusable,
      contentProtection: p.contentProtection ?? DEFAULTS.contentProtection,
    };
    if (p.monitor !== undefined) o.monitor = p.monitor;
    if (p.lowLatencySurface !== undefined) o.lowLatencySurface = p.lowLatencySurface;
    if (p.backdrop !== undefined) o.backdrop = p.backdrop;
    if (p.corner !== undefined) o.corner = p.corner;
    if (p.shadow !== undefined) o.shadow = p.shadow;
    if (p.maxWidth !== undefined) o.maxWidth = p.maxWidth;
    if (p.maxHeight !== undefined) o.maxHeight = p.maxHeight;
    if (p.aspectRatio !== undefined) o.aspectRatio = p.aspectRatio;
    if (p.opacity !== undefined) o.opacity = p.opacity;
    if (p.visibleOnAllWorkspaces !== undefined) o.visibleOnAllWorkspaces = p.visibleOnAllWorkspaces;
    if (p.trafficLightPosition !== undefined) o.trafficLightPosition = p.trafficLightPosition;
    if (p.minWidth !== undefined) o.minWidth = p.minWidth;
    if (p.minHeight !== undefined) o.minHeight = p.minHeight;
    if (p.cover !== undefined) o.cover = p.cover;
    return JSON.stringify(o);
  };

  const sync = () => {
    if (closed || !node || !windowId) return;
    const now = options();
    if (now === sent) return;
    sent = now;
    __sk_window_set_options(node.__skId, now);
  };

  const metrics = (): SkWindowMetrics => ({ width: state.width, height: state.height, scale: state.scale });
  const releaseInput = (reason: "blur" | "hide" | "close") => {
    if (node) for (const listener of windowInputLoss) listener(node, reason);
  };

  const control = (action: string) => {
    if (!closed && node && windowId) __sk_window_control(node.__skId, action);
  };

  const onEvent = (kind: string, detailJson: string) => {
    if (closed) return;
    let detail: Partial<SkWindowRect & SkWindowShown & SkWindowState & { message: string }> = {};
    try {
      detail = JSON.parse(detailJson) as typeof detail;
    } catch {
      /* the host always sends an object; an unparsable one is not worth throwing over */
    }
    switch (kind) {
      case "open":
        windowId = detail.windowId ?? 0;
        state.windowId = windowId;
        state.maximized = !!detail.maximized;
        state.minimized = !!detail.minimized;
        sync();
        on.open(windowId);
        break;
      case "error":
        node = null;
        on.error(detail.message ?? "");
        break;
      case "maximize":
      case "unmaximize":
      case "minimize":
      case "restore":
        state.maximized = !!detail.maximized;
        state.minimized = !!detail.minimized;
        on[kind]();
        break;
      case "show":
        if (detail.width) state.width = detail.width;
        if (detail.height) state.height = detail.height;
        if (detail.scale) state.scale = detail.scale;
        on.show({ firstFrameMs: detail.firstFrameMs ?? 0, ...metrics() });
        break;
      case "hide":
        releaseInput("hide");
        on.hide();
        break;
      case "focus":
        on.focus();
        break;
      case "blur":
        releaseInput("blur");
        on.blur();
        break;
      case "resize":
        state.width = detail.width ?? 0;
        state.height = detail.height ?? 0;
        state.scale = detail.scale ?? 1;
        on.resize(metrics());
        break;
      case "move": {
        const { x, y, width, height } = detail;
        if (x !== undefined && y !== undefined && width !== undefined && height !== undefined) {
          on.move({ x, y, width, height });
        }
        break;
      }
    }
  };

  return {
    options,
    sync,
    open(target) {
      if (node) return;
      node = target;
      // The host defers the open by one effect cycle (it nests in the primary window's update), so
      // no handle is returned; the window id comes with `open`. Un-painting is immediate: a node in
      // two element trees for one frame aliases gpui's scroll state and hitboxes.
      sent = options();
      __sk_window_open(
        target.__skId,
        sent,
        () => {
          const already = closed;
          closed = true;
          windowId = 0;
          state.windowId = 0;
          state.maximized = state.minimized = false;
          if (!already) {
            releaseInput("close");
            on.close();
          }
        },
        onEvent,
      );
    },
    close() {
      if (closed || !node) return;
      closed = true;
      releaseInput("close");
      state.maximized = state.minimized = false;
      __sk_window_close(node.__skId);
      if (windowId) on.close();
    },
    focus(options) {
      if (!closed && node && windowId) __sk_window_focus(node.__skId, options?.keyboard !== false);
    },
    minimize: () => control("minimize"),
    maximize: () => control("maximize"),
    unmaximize: () => control("unmaximize"),
    toggleMaximize: () => control("toggleMaximize"),
    restore: () => control("restore"),
    getBounds() {
      if (closed || !node || !windowId) return null;
      const raw = __sk_window_bounds(node.__skId);
      return typeof raw === "string" ? (JSON.parse(raw) as SkWindowRect) : null;
    },
    mapFromMain(target) {
      if (closed || !node || !target || typeof __sk_window_map_rect !== "function") return null;
      const raw = __sk_window_map_rect(node.__skId, target.__skId);
      if (typeof raw !== "string") return null;
      const [x, y, w, h] = JSON.parse(raw) as number[];
      return { x: x!, y: y!, width: w!, height: h! };
    },
  };
}

export const SK_WINDOW_CREATION_TIME_PROPS: readonly string[] = CREATION_TIME_ONLY;
