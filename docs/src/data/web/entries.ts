import type { Platform, Release, Status, ValueSupport } from "../css/entries";
import { compat } from "./bcd";

export type Kind = "interface" | "method" | "property" | "event" | "function" | "element" | "api" | "feature";

export const categories = [
  "Language and scheduling",
  "DOM and events",
  "Networking",
  "Streams, binary data and encoding",
  "Storage and files",
  "Graphics and media",
  "System integration",
] as const;
export type Category = (typeof categories)[number];

/** Section prose from the coverage page that applies to the whole category. Inline code is Markdown. */
export const categoryNotes: Readonly<Partial<Record<Category, string>>> = {};

export interface WebEntry {
  slug: string;
  name: string;
  kind: Kind;
  category: Category;
  summary: string;
  status: Status;
  platforms: Record<Platform, Status>;
  since?: Release;
  experimental?: boolean;
  /** Deprecated on the web (BCD), as opposed to `status: "deprecated"` in Skathi. */
  webDeprecated?: boolean;
  skathiOnly?: boolean;
  mdn?: string;
  values?: ValueSupport[];
  /** What works and how it behaves. */
  notes?: string[];
  /** What differs from browsers. */
  limitations?: string[];
  /** What to write instead. */
  workaround?: string;
  related?: string[];
  aliases?: string[];
}

type Extra = Partial<
  Pick<WebEntry, "values" | "notes" | "limitations" | "workaround" | "related" | "aliases" | "skathiOnly" | "since">
> & { slug?: string; platforms?: Record<Platform, Status> };

interface Draft extends Extra {
  name: string;
  kind: Kind;
  status: Status;
  summary: string;
}

const OK = "supported";
const PART = "partial";
const PLAN = "planned";
const HOLD = "on-hold";
const NO = "not-planned";
const GONE = "deprecated";

const FIRST_RELEASE: Release = "0.2.0";
const NOT_ON_LINUX: Record<Platform, Status> = { windows: OK, macos: OK, linux: PLAN };

const draft =
  (kind: Kind) =>
  (name: string, status: Status, summary: string, x: Extra = {}): Draft => ({ name, kind, status, summary, ...x });
const iface = draft("interface");
const method = draft("method");
const prop = draft("property");
const fn = draft("function");
const named =
  (kind: Kind) =>
  (slug: string, name: string, status: Status, summary: string, x: Extra = {}): Draft => ({
    slug,
    name,
    kind,
    status,
    summary,
    ...x,
  });
const api = named("api");
const feat = named("feature");
const el = named("element");
const ev = named("event");

function slugFor(d: Draft): string {
  if (d.slug !== undefined) return d.slug;
  return d.name
    .replace(/\(\)$/, "")
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1-$2")
    .replace(/[^A-Za-z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
    .toLowerCase();
}

function section(category: Category, drafts: readonly Draft[]): WebEntry[] {
  return drafts.map(({ platforms, ...d }) => {
    const slug = slugFor(d);
    const e: WebEntry = {
      ...d,
      slug,
      category,
      platforms: platforms ?? { windows: d.status, macos: d.status, linux: d.status },
    };
    if (d.status === OK || d.status === PART) e.since = d.since ?? FIRST_RELEASE;
    const info = compat(e);
    if (info?.mdn !== undefined) e.mdn = info.mdn;
    if (info?.experimental) e.experimental = true;
    if (info?.deprecated) e.webDeprecated = true;
    return e;
  });
}

const TIMERS = ["set-timeout", "set-interval", "queue-microtask"];
const FRAME_LOOP = "Driven by the window's frame loop.";
const ERROR_REPORT = "Uncanceled errors reach the host's error report.";
const ERRORS = ["report-error", "error-event", "onerror"];
const PERFORMANCE = ["performance-now", "performance-time-origin", "performance-memory"];
const PERFORMANCE_TIMELINE = ["performance-mark", "performance-measure", "performance-observer"];
const WORKERS = ["web-workers", "shared-worker", "message-channel", "broadcast-channel"];

const languageAndScheduling = section("Language and scheduling", [
  fn("setTimeout", OK, "Runs a function once after a delay.", {
    related: TIMERS.filter((s) => s !== "set-timeout"),
    aliases: ["clearTimeout", "timers"],
  }),
  fn("setInterval", OK, "Runs a function repeatedly at a fixed interval.", {
    related: TIMERS.filter((s) => s !== "set-interval"),
    aliases: ["clearInterval", "timers"],
  }),
  fn("queueMicrotask", OK, "Queues a function to run as a microtask, before control returns to the event loop.", {
    related: TIMERS.filter((s) => s !== "queue-microtask"),
    aliases: ["microtask"],
  }),
  fn("requestAnimationFrame", OK, "Calls a function before the next repaint.", {
    notes: [FRAME_LOOP],
    related: ["request-idle-callback"],
    aliases: ["rAF", "cancelAnimationFrame"],
  }),
  fn("requestIdleCallback", OK, "Calls a function when the event loop is idle.", {
    notes: [FRAME_LOOP],
    related: ["request-animation-frame"],
    aliases: ["cancelIdleCallback"],
  }),
  fn("structuredClone", OK, "Deep-copies a value with the structured clone algorithm.", {
    notes: [
      "`FileSystemHandle` objects can be cloned too.",
      "`{ transfer }` moves `ArrayBuffer`s, `MessagePort`s and `ImageBitmap`s instead of copying them.",
    ],
    related: ["file-system-access"],
  }),
  fn("reportError", OK, "Reports an error to the global error handlers as if it were uncaught.", {
    notes: [ERROR_REPORT],
    related: ERRORS.filter((s) => s !== "report-error"),
  }),
  iface("ErrorEvent", OK, "The event dispatched for a script error, with its message, source and location.", {
    notes: [ERROR_REPORT],
    related: ERRORS.filter((s) => s !== "error-event"),
  }),
  ev("onerror", "onerror", PART, "The global handler for the `error` event fired by uncaught script errors.", {
    notes: [ERROR_REPORT],
    limitations: [
      "Only `reportError` and the `ResizeObserver` loop error reach it. An exception thrown by an event listener, a timer, `requestAnimationFrame` or an idle callback goes to the host's error log instead.",
      'It runs after every listener added with `addEventListener("error", ...)`, wherever it was assigned.',
    ],
    related: ERRORS.filter((s) => s !== "onerror"),
    aliases: ["window.onerror", "error event"],
  }),
  method("performance.now()", OK, "Returns a high-resolution timestamp relative to the time origin.", {
    related: PERFORMANCE.filter((s) => s !== "performance-now"),
  }),
  prop("performance.timeOrigin", OK, "The high-resolution timestamp that `performance.now()` counts from.", {
    related: PERFORMANCE.filter((s) => s !== "performance-time-origin"),
  }),
  prop("performance.memory", OK, "Chrome's non-standard figures for the JS heap: used, total and the limit.", {
    since: "0.11.0",
    notes: [
      "`usedJSHeapSize` is the bytes of the objects the last collection found alive, and `totalJSHeapSize` the bytes the heap has reserved, read from JavaScriptCore when the property is read. As in Chrome, they leave out the bytes of ArrayBuffers and other memory JS objects hold outside the heap.",
      "`jsHeapSizeLimit` is the memory JavaScriptCore sizes its heap against: the machine's RAM, or less where the OS caps the process. JavaScriptCore has no fixed heap limit as V8 has.",
      "Each read gives a new object. The figures are not rounded or delayed as Chrome's are.",
    ],
    related: PERFORMANCE.filter((s) => s !== "performance-memory"),
    aliases: ["MemoryInfo", "usedJSHeapSize", "totalJSHeapSize", "jsHeapSizeLimit", "heap size", "gc.stats"],
  }),
  method("performance.mark", NO, "Adds a named timestamp to the performance timeline.", {
    related: PERFORMANCE_TIMELINE.filter((s) => s !== "performance-mark"),
  }),
  method("performance.measure", NO, "Adds a named duration between two marks to the performance timeline.", {
    related: PERFORMANCE_TIMELINE.filter((s) => s !== "performance-measure"),
  }),
  iface("PerformanceObserver", NO, "Observes new entries in the performance timeline.", {
    related: PERFORMANCE_TIMELINE.filter((s) => s !== "performance-observer"),
  }),
  api("web-workers", "Web Workers", OK, "Runs a script in a background thread (`Worker`).", {
    since: "0.12.0",
    notes: [
      '`new Worker(new URL("./w.ts", import.meta.url), { type: "module" })` and Vite\'s `?worker`, `?worker&url` and `?worker&inline` imports. The build bundles each worker, with what it imports, into one script; a module worker keeps top-level `await` and `import.meta.url`. See [Workers](/guides/workers/).',
      "Each worker is a thread with a JavaScript VM of its own. A message is a structured clone; `ArrayBuffer`, `MessagePort` and `ImageBitmap` can be transferred instead.",
      "A worker has the web APIs that need no window: `fetch`, `WebSocket`, `XMLHttpRequest`, `indexedDB`, streams, `crypto`, `ImageBitmap`, timers and the rest. A worker can start workers of its own.",
      "A worker has WebGPU without a canvas: `navigator.gpu`, a device of its own, compute and render passes to textures. See [WebGPU in a worker](/guides/workers/#webgpu-in-a-worker).",
      "A worker file imports the `skathi:` modules that need no window (`binary`, `collections`, `encoding`, `ffi`, `fs`, `gpu`, `image`, `memory`, `network`, `numeric`, `os`, `process`, `runtime`, `text`, `time`, `toml`, `units`), `.toml` files and `.slang` shaders. See [Skathi modules in a worker](/guides/workers/#skathi-modules-in-a-worker).",
      "`terminate()` stops a worker even inside a loop that never yields. An error the worker does not handle reaches its `Worker` as an `ErrorEvent`, then the app's error report.",
      'On Windows and Linux, [Mini AOT](/guides/aot/#what-you-ship) embeds workers in the published executable with `"publishSingleFile": true`. Otherwise, ship each `*.worker.image.dll` on Windows or `*.worker.image.so` on Linux beside the executable. On macOS, keep each signed `*.worker.image.dylib` in the app bundle.',
    ],
    limitations: [
      "A worker has no DOM, `localStorage`, clipboard, Web Audio, canvas, `OffscreenCanvas` or native modules. Importing `skathi:app`, `serial` or another module that is only on the page stops the build.",
      "JavaScriptCore supports app files, `blob:` URLs and `data:` URLs. Mini requires bundled workers. A network URL throws a `SecurityError`.",
      "Starting a worker takes about 50 to 60 ms, and an idle worker holds about 18 MB. At most 32 run at once; further ones start as others end.",
      "No `SharedArrayBuffer` shared between workers, no `Atomics.wait`, and streams cannot be transferred.",
    ],
    related: WORKERS.filter((s) => s !== "web-workers"),
    aliases: ["Worker", "new Worker", "dedicated worker", "DedicatedWorkerGlobalScope", "?worker", "importScripts"],
  }),
  iface("SharedWorker", HOLD, "A worker shared by several browsing contexts.", {
    limitations: [
      "On hold: an app's windows share one realm, so one `Worker` already serves all of them.",
      "A `?sharedworker` import or `new SharedWorker(new URL(…))` builds, and constructing it throws a `NotSupportedError`.",
    ],
    workaround: "Start a `Worker` and share it between the app's windows.",
    related: WORKERS.filter((s) => s !== "shared-worker"),
  }),
  iface("MessageChannel", OK, "A pair of connected ports for passing messages between contexts.", {
    since: "0.12.0",
    notes: [
      "Works on the page and in workers. A port transferred to a worker or from one keeps the messages already queued for it.",
      "A port holds its messages until `start()` is called or `onmessage` is set.",
    ],
    related: WORKERS.filter((s) => s !== "message-channel"),
    aliases: ["MessagePort"],
  }),
  iface("BroadcastChannel", OK, "Sends messages to every listener on a named channel.", {
    notes: [
      "Messages reach every other open channel of the same name, in the app and in its workers of the same origin.",
    ],
    related: WORKERS.filter((s) => s !== "broadcast-channel"),
  }),
]);

const DOM_NOTE = "The DOM is Skathi's element tree, rendered natively.";
const DOM = ["elements-and-attributes", "get-computed-style", "element-from-point", "scroll-into-view"];
const EVENTS = [
  "event",
  "custom-event",
  "event-target",
  "ui-event",
  "mouse-event",
  "pointer-event",
  "keyboard-event",
  "wheel-event",
  "gesture-event",
  "focus-event",
  "input-event",
  "drag-event",
];
const OBSERVER_NOTE = "Callbacks run after layout, before paint, as in a browser.";
const DIALOG_WORKAROUND = 'Ask in the app\'s own UI, such as a Vue component with `role="dialog"`.';
const DIALOGS = ["alert", "confirm", "prompt"];
const NO_SHADOW = "Use Vue components.";

const eventIface = (
  name: string,
  summary: string,
  aliases: string[] = [],
  status: Status = OK,
  limitations?: string[],
) => {
  const slug = slugFor({ name, kind: "interface", status, summary });
  return iface(name, status, summary, {
    related: EVENTS.filter((s) => s !== slug),
    ...(aliases.length > 0 ? { aliases } : {}),
    ...(limitations ? { limitations } : {}),
  });
};

const domAndEvents = section("DOM and events", [
  api(
    "elements-and-attributes",
    "Elements and attributes",
    OK,
    "The document tree: elements, their attributes and the methods to create, find and change them.",
    {
      notes: [DOM_NOTE],
      related: DOM.filter((s) => s !== "elements-and-attributes"),
      aliases: ["DOM", "Element", "attributes", "setAttribute", "getAttribute"],
    },
  ),
  el("input-type-color", "<input type=color>", OK, "A form control that lets the user pick a color.", {
    since: "0.5.0",
    notes: [
      "A click, Enter, Space or `showPicker()` opens a picker Skathi draws under the input: a saturation and brightness square, a hue wheel or a triangle, a hue slider, fields in hex, RGB, HSL, HSV or OKLCH, and the app's recent colors, in the input's light or dark `color-scheme`. On Windows it is a popup window of its own and may extend past the app's window; on macOS and Linux it is drawn inside the window.",
      "Dragging, the arrow keys and typing fire `input` as the color moves; Enter or a click outside commits with `change`; Escape restores the value the picker opened with.",
      '`value` follows the HTML standard: `#rrggbb` by default, `color(srgb r g b / a)` with `alpha`, and `color(display-p3 r g b)` with `colorspace="display-p3"`. Any CSS color can be assigned and is converted to the input\'s space.',
      "The input fires a cancelable `showpicker` event before any picker opens: `preventDefault()` keeps it closed so the app can show its own.",
      '`"colorPicker": "system"` in `sk.config.json` opens the OS color dialog instead. It ignores `alpha`, `colorspace` and `hdr`; its pick is converted to the input\'s space.',
    ],
    values: [
      {
        value: "alpha",
        status: OK,
        note: "An alpha slider; `value` is `color(srgb r g b / a)` with 8-bit channels, or the `display-p3` form with `/ a`.",
      },
      {
        value: 'colorspace="limited-srgb"',
        status: OK,
        note: "The default: sRGB with 8-bit channels.",
      },
      {
        value: 'colorspace="display-p3"',
        status: OK,
        note: "The picker works in Display P3 coordinates and `value` is `color(display-p3 r g b)`, unrounded. Swatches are painted as the window shows them.",
      },
      {
        value: "hdr",
        status: OK,
        note: "Skathi only. An intensity in stops, −10 to +10, multiplies the color; `value` is linear light that can pass 1: `color(srgb-linear r g b)`, or `color(display-p3-linear r g b)` with `display-p3`.",
      },
    ],
    limitations: ["No eyedropper."],
    related: ["html-input-element-show-picker", "showpicker"],
    aliases: ["color input", "color picker", "color well"],
  }),
  method("HTMLInputElement.showPicker()", OK, "Opens an input's picker from script.", {
    since: "0.5.0",
    notes: [
      "Opens the color picker of `<input type=color>` and the file dialog of `<input type=file>`, after the `showpicker` event of a color input.",
      "Needs a user gesture: without one it throws a `NotAllowedError`, and on a disabled input an `InvalidStateError`.",
    ],
    limitations: ["Other input types have no picker: the call does nothing, with an advisory."],
    related: ["input-type-color", "input-type-file", "showpicker"],
  }),
  ev(
    "showpicker",
    "showpicker",
    OK,
    "Fired at a color input before its picker opens; cancel it to show your own picker.",
    {
      since: "0.5.0",
      skathiOnly: true,
      notes: [
        "Bubbles and is cancelable. It fires for a click, Enter, Space, a `<label>` and `showPicker()`, after the user-gesture check.",
        "After `preventDefault()` nothing opens; set `value` and dispatch `input` and `change` from your own picker.",
      ],
      related: ["input-type-color", "html-input-element-show-picker"],
      aliases: ["onshowpicker", "custom color picker"],
    },
  ),
  method("getComputedStyle", PART, "Returns the resolved values of the CSS properties of an element.", {
    notes: [DOM_NOTE],
    limitations: [
      'Only a set of properties is published: `display`, `position`, `visibility`, `overflow`, `overflow-x`, `overflow-y`, `opacity`, `z-index`, `pointer-events`, `transform`, `backdrop-filter`, `animation-name`, `animation-duration`, `animation-delay`, `animation-fill-mode`, `transition-property`, `transition-duration`, `transition-delay`, `width`, `height`, `padding-*`, `margin-*`, `border-*-width`, `direction`, `font-size`, `color`, `text-shadow` and every custom property. Any other property reads `""`, with an advisory.',
      "`translate`, `rotate`, `scale`, `perspective`, `filter` and `contain` always read `none`, `will-change` and `scrollbar-gutter` read `auto`, `container-type` reads `normal` and `direction` reads `ltr`.",
    ],
    related: DOM.filter((s) => s !== "get-computed-style"),
    aliases: ["window.getComputedStyle"],
  }),
  method("elementFromPoint", OK, "Returns the topmost element at a point in the viewport.", {
    notes: [DOM_NOTE],
    related: DOM.filter((s) => s !== "element-from-point"),
    aliases: ["document.elementFromPoint"],
  }),
  method("scrollIntoView", OK, "Scrolls an element's ancestors so that the element is visible.", {
    notes: [DOM_NOTE],
    related: [...DOM.filter((s) => s !== "scroll-into-view"), "smooth-scrolling"],
    aliases: ["element.scrollIntoView"],
  }),
  eventIface("Event", "The base interface of every event dispatched in the DOM."),
  eventIface("CustomEvent", "An event that carries application data in its `detail`."),
  eventIface(
    "EventTarget",
    "An object that can receive events and have listeners for them.",
    ["addEventListener", "removeEventListener", "dispatchEvent"],
    PART,
    [
      "On an element, the `signal` option is ignored: aborting it leaves the listener in place, so call `removeEventListener`. On `window` and `document` it works.",
      'On an element, `addEventListener` with an all-lowercase name the host never delivers, such as `"beforeclose"`, adds nothing and logs an advisory. Name custom events with a dash, a dot or a capital, such as `"before-close"`.',
      "A template listener such as `@before-close` on a native element is dropped with an advisory. Add it with `addEventListener`, or use a component `emit`.",
    ],
  ),
  eventIface("UIEvent", "The base interface of user interface events.", ["UI events"]),
  eventIface("MouseEvent", "An event from a pointing device such as a mouse.", ["mouse events"]),
  eventIface(
    "PointerEvent",
    "An event from a pointing device, with its button state and position.",
    ["pointer events"],
    PART,
    [
      'Events from the host come from the mouse (`pointerType` `"mouse"`, `pointerId` `1`), a pen (`"pen"`, `pointerId` `2`) or a finger (`"touch"`, a `pointerId` of its own per contact). The mouse and the pen are always primary; of the fingers, the first contact of a touch sequence is.',
      "A mouse reports pressure `0.5` while a button is down and `0` on release. A macOS Force Touch trackpad also reports measured pressure during a press.",
      "`width` and `height` are a finger's contact size where the touch screen reports it, and `1` otherwise and for the mouse and the pen.",
    ],
  ),
  prop("PointerEvent.pointerType", PART, 'The kind of device behind the event: `"mouse"`, `"pen"` or `"touch"`.', {
    since: "0.5.0",
    platforms: { windows: PART, macos: PART, linux: PART },
    notes: [
      'A stylus reports `"pen"` with `pointerId` `2`, the mouse `"mouse"` with `1`. Each is the primary pointer of its type.',
      "A pen hovering in range fires `pointerover`, `pointerenter` and `pointermove` with `buttons` `0`; leaving range fires `pointerout` and `pointerleave`.",
      "The compatibility mouse events follow a pen's pointer events, unless `pointerdown` called `preventDefault()`; then the stroke's `mousedown`, `mousemove` and `mouseup` are not fired.",
      "On Windows, pen input comes from `WM_POINTER` messages. Press-and-hold right-click, flicks and the Windows Ink feedback ripples are turned off for the window.",
      "On macOS, AppKit's tablet events are the pen, and leaving proximity ends its hover.",
      "On Linux, Wayland compositors that offer `zwp_tablet_v2` deliver pens.",
      'Each finger on a touch screen is a pointer of its own, `"touch"`, with a `pointerId` that no other pointer has while it is down. There is no fixed limit on contacts at once. The first contact of a touch sequence is primary (`isPrimary`); when it lifts while others are down, none becomes primary until all have lifted.',
      "A finger cannot hover: `pointerover` and `pointerenter` come just before its `pointerdown`, `pointerout` and `pointerleave` just after its `pointerup` or `pointercancel`. Each pointer event comes before the finger's `TouchEvent` for the same change.",
      "A finger is captured to the element it went down on, as on the web, until it lifts or a listener calls `releasePointerCapture`. With a `pointerdown` listener on the path, `gotpointercapture` follows it.",
      "The compatibility mouse events come only after a tap, as in Chrome: one finger that stayed within 15 px and was not joined by another. After its `touchend` the mouse moves to where it lifted (`mouseover`, `mouseenter`, and `mouseout`, `mouseleave` at the previous tap's element), then `mousemove`, `mousedown`, `mouseup` and `click`. The mouse stays there until the next tap or real mouse input. A `preventDefault()` on its `pointerdown` keeps `mousedown`, `mousemove` and `mouseup` from firing; `click` and the mouse boundary events still fire. Two taps within the system's double-click time and distance fire `dblclick`, with `detail` counting the taps.",
      "A mouse or pen moving while the primary finger is down cancels the finger: it gets `pointercancel` before the mouse's own events.",
      "Once a finger moves past 15 px and `touch-action` allows a pan that way, the host pans: every finger down gets `pointercancel`, then `pointerout` and `pointerleave`, and no more pointer events until it lifts, as in Chrome. A finger that lands during a pan or a pinch joins it: its `pointerdown` is followed at once by `pointercancel`. This happens even when there is nothing to scroll. Two fingers spreading or pinching past 15 px start a pinch the same way, also after `touch-action` kept the first finger from panning; when one of the two lifts, the finger left can pan. A finger dragging never selects text. A finger that lands on a scrollbar drags it, and one in an open color picker works it, as the mouse does. In an open `<select>` list a finger dragging up or down scrolls the list and a tap picks an option; a list drawn inside the window does not fling. Set `touch-action: none` on what a finger drags to keep its pointer events.",
      "A finger held still for 500 ms fires `contextmenu` at it, with `button` `2`, as a right click does; there is no `click` when it lifts. Moving past 15 px or a second finger before then stops it, and so does a cancelled `touchstart`.",
      "`:active` applies while a finger is down and ends when a pan or pinch takes it. After a tap, `:hover` stays on the tapped element until the next touch or real mouse input, as in Chrome.",
      "On Windows, touch comes from `WM_POINTER` messages, with the contact rectangle and pressure where the screen reports them. A finger held still fires no `pointermove`. A contact Windows cancels, such as a rejected palm, never fires `pointerdown` when it is rejected at once, or fires `pointercancel` when it was already down. Windows does not turn the contacts into mouse input as well.",
      "On Linux under Wayland, touch comes from the seat's `wl_touch`, each frame of the compositor's events applied at once. `width` and `height` are the contact ellipse's minor and major axes where the compositor sends a shape, and the orientation where it sends one; `wl_touch` has no pressure, so `pressure` reads as for a finger without it. A `wl_touch.cancel` (the compositor taking the touch for a gesture of its own) ends every finger down with `pointercancel`. Wayland does not turn the contacts into mouse input.",
      "Under Wayland, a first finger landing on a `-webkit-app-region: drag` area moves the window through the compositor, as a mouse press there does, and the page sees no event for it. `startDragging()` and `startResizeDragging()` called from a finger's `pointerdown` hand that finger to the compositor too, and called later the newest finger on the window; it ends for the page with `pointercancel`.",
    ],
    limitations: ['On macOS the host delivers no touch input; `"touch"` comes on Windows and under Wayland.'],
    related: [
      "pointer-event",
      "pointer-event-pressure",
      "pointer-event-get-coalesced-events",
      "navigator-max-touch-points",
      "touch-hardware",
    ],
    aliases: ["pen", "stylus", "touch", "finger", "multi-touch", "pointerId", "isPrimary"],
  }),
  prop("PointerEvent.pressure", PART, "How hard the pen tip or Force Touch trackpad is pressed, from 0 to 1.", {
    since: "0.5.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "A pen reports `0` while hovering and on `pointerup`. A device without pressure data, such as the mouse, reports `0.5` while a button is down.",
      "On Windows, it is the pen's `POINTER_PEN_INFO` pressure, 0 to 1024, scaled to 0 to 1; a pen that does not report pressure reads `0.5` while touching.",
      "On macOS, a pen supplies its tablet pressure. A Force Touch trackpad reports a normal press in the lower half of the range and a force click in the upper half. A change in pressure alone fires a mouse `pointermove`.",
      "On Linux with Wayland, it is the tablet tool's pressure axis, 0 to 65535, scaled to 0 to 1.",
      "A finger reports its `POINTER_TOUCH_INFO` pressure, 0 to 1024 scaled to 0 to 1, on a touch screen that measures it, and `0.5` while down on one that does not.",
    ],
    limitations: [],
    related: ["pointer-event-pointer-type", "pointer-event-tangential-pressure", "pointer-event-tilt-x"],
  }),
  prop("PointerEvent.tangentialPressure", PART, "The barrel pressure of an airbrush-style pen, from -1 to 1.", {
    since: "0.5.0",
    platforms: { windows: PART, macos: OK, linux: PART },
    notes: [
      "On macOS, it is the tablet event's `tangentialPressure`.",
      "On Linux with Wayland, it is the tablet tool's slider axis.",
    ],
    limitations: ["On Windows, pen input has no barrel pressure, so it is always `0`."],
    related: ["pointer-event-pressure"],
  }),
  prop("PointerEvent.tiltX", PART, "The pen's tilt toward the x and y axes, in whole degrees from -90 to 90.", {
    since: "0.5.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "`tiltX` leans toward the right, `tiltY` toward the user. Both are `0` for an upright pen and for the mouse.",
      "On Windows, they are the pen's `POINTER_PEN_INFO` tilt; a pen without tilt sensors reads `0`.",
      "On macOS, they are the tablet event's `tilt`, scaled from -1..1 to degrees.",
      "On Linux with Wayland, they are the tablet tool's tilt axis.",
    ],
    limitations: [],
    related: ["pointer-event-altitude-angle", "pointer-event-twist"],
    aliases: ["tiltY"],
  }),
  prop(
    "PointerEvent.altitudeAngle",
    PART,
    "The pen's angle above the surface and its direction around it, in radians.",
    {
      since: "0.5.0",
      platforms: { windows: OK, macos: OK, linux: PART },
      notes: [
        "`altitudeAngle` is π/2 for an upright pen and `0` for one lying flat; `azimuthAngle` runs clockwise from the positive x axis.",
        "Both are computed from `tiltX` and `tiltY`, as the specification converts them. A constructed event given only the angles gets the tilt from them.",
      ],
      limitations: [],
      related: ["pointer-event-tilt-x"],
      aliases: ["azimuthAngle"],
    },
  ),
  prop("PointerEvent.twist", PART, "The pen's rotation about its own axis, in whole degrees from 0 to 359.", {
    since: "0.5.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "On Windows, it is the pen's `POINTER_PEN_INFO` rotation; most pens do not report one and read `0`.",
      "On macOS, it is the tablet event's `rotation`.",
      "On Linux with Wayland, it is the tablet tool's rotation axis.",
    ],
    limitations: [],
    related: ["pointer-event-tilt-x"],
  }),
  method("PointerEvent.getCoalescedEvents()", OK, "Returns the readings a `pointermove` stands for, oldest first.", {
    since: "0.5.0",
    notes: [
      "Moves are delivered once a frame. The readings since the last one each come back as a `PointerEvent` with its own position, pressure, tilt, `movementX`/`movementY` and `offsetX`/`offsetY`; the last one matches the event itself.",
      "On Windows, a pen's readings include the ones Windows batched into a single message (`GetPointerPenInfoHistory`).",
      "The mouse's moves within a frame are its readings too.",
      "Each reading's `timeStamp` is when the hardware took it, on the `performance.now()` clock, so it is never later than the `pointermove`'s own. A pen's comes from the platform: on Windows the reading's performance counter (or its message time, when the device leaves that out), on macOS the tablet event's `timestamp`, on Wayland the tool frame's time.",
      "Events other than `pointermove` return an empty list.",
    ],
    limitations: ["A mouse reading's `timeStamp` is when the host received the move, not a hardware time."],
    related: ["pointer-event", "pointer-event-get-predicted-events", "pointerrawupdate"],
    aliases: ["coalescedEvents"],
  }),
  method("PointerEvent.getPredictedEvents()", OK, "Returns positions the pointer is expected to reach next.", {
    since: "0.5.0",
    notes: [
      "A `pointermove` from a pen or the mouse lists where the pointer is expected after its last reading: up to three predictions, 1/180 s apart, so at most about 17 ms ahead. Each has the predicted position, `movementX`/`movementY` from the one before and the predicted time as `timeStamp`; pressure, tilt and the buttons are the event's own.",
      "The predictor is the Kalman predictor of Google's ink stroke modeler, with the parameters of its tests. How many predictions a move gets depends on its confidence: it grows over a stroke's first 20 readings and falls when the pointer moves slower than about 3 cm/s, when the filter's estimate strays from the latest reading, and when the predicted path curves away from a straight line, so the list shortens or empties on slow movement, sharp turns and braking instead of overshooting.",
      "It starts once a stroke has four readings and starts over on a press, a release, leaving the window or a pause of more than 20 ms; until then the list is empty.",
      "A constructed event returns the `predictedEvents` it was given.",
    ],
    related: ["pointer-event-get-coalesced-events"],
    aliases: ["predictedEvents"],
  }),
  ev(
    "pointerrawupdate",
    "pointerrawupdate",
    NO,
    "Fires for every pointer reading, ahead of the frame's `pointermove`.",
    {
      notes: [
        "Skathi delivers pointer input once per frame and draws once per frame, so handling each reading as it arrives would not show it any sooner.",
      ],
      workaround:
        "Read every reading since the last frame, each with its own `timeStamp`, from `getCoalescedEvents()` on `pointermove`.",
      related: ["pointer-event-get-coalesced-events"],
    },
  ),
  eventIface("KeyboardEvent", "An event from a key press or release.", ["keyboard events"], PART, [
    "Desktop keydown and keyup report the layout's `key`, the physical `code`, and the held modifier flags. `location` distinguishes left (1), right (2), and keypad (3) keys. Other keys use 0. Held keydown events set `repeat`.",
    "Legacy `keyCode` and `charCode` are unavailable.",
  ]),
  eventIface("WheelEvent", "An event from a mouse wheel or similar input.", ["wheel events"]),
  iface("GestureEvent", PART, "A phased trackpad gesture with its cumulative scale and physical modifier keys.", {
    since: "0.6.0",
    aliases: ["pinch", "gesturestart", "gesturechange", "gestureend"],
    notes: [
      "Desktop trackpad magnification sends gesturestart, gesturechange and gestureend to the element where the gesture began. Read clientX and clientY for the current gesture position.",
      "A scale update sends Ctrl+wheel to the element under the gesture centre. Cancelling the associated gesture event suppresses that wheel, including when gestureend carries the last change in scale.",
      "On macOS the trackpad's magnify events are the gesture; `touch-action` does not apply to it. Trackpad rotation and smart zoom (a two-finger double tap) fire nothing.",
    ],
    limitations: ["The native input backends currently report rotation as 0."],
    related: ["wheel-event"],
  }),
  eventIface("FocusEvent", "An event fired when an element gains or loses focus.", ["focus events"]),
  eventIface("InputEvent", "An event fired when editable content changes.", ["input events"]),
  eventIface("DragEvent", "An event of a drag-and-drop interaction.", ["drag events", "drag and drop"]),
  iface("TouchEvent", PART, "An event from a touch surface, with its list of touch points.", {
    platforms: { windows: PART, macos: NO, linux: PART },
    notes: [
      "On Windows and on Linux under Wayland a touch screen fires `touchstart`, `touchmove`, `touchend` and `touchcancel`, each after the finger's pointer event for the same change. There is no fixed limit on fingers at once.",
      "Each finger's events go to the element it went down on for its whole life, also once it moves off it. When that element leaves the document, they still go to it, and only its own listeners and those of its detached ancestors hear them, as in Chrome.",
      "`touches` lists every finger down, `targetTouches` those that started on the event's target, `changedTouches` the fingers that changed. Moves arrive once a frame: one `touchmove` per target, with every finger on it that moved. A `touchend` or `touchcancel` lists its finger only in `changedTouches`.",
      "`Touch.identifier` is the finger's `pointerId`. `clientX`/`clientY` and `pageX`/`pageY` are window CSS px (the window does not scroll), `screenX`/`screenY` add the window's position on screen.",
      "`radiusX` and `radiusY` are half the contact rectangle's width and height, `rotationAngle` the contact's orientation in `[0, 90)`, and `force` its pressure from 0 to 1, each where the touch screen reports it and `0` otherwise, as the spec has it. Under Wayland the radii are half the contact ellipse's axes and `force` is always `0`: `wl_touch` reports no pressure.",
      "`touchstart`, `touchmove` and `touchend` are cancelable when a listener on the path is not passive; `touchcancel` never is. Listeners for `touchstart` and `touchmove` on `window`, `document` and `<body>` are passive unless `{ passive: false }` says otherwise.",
      "`preventDefault()` on `touchstart`, `touchmove` or `touchend` keeps the tap's compatibility mouse events and `click` from firing.",
      "`preventDefault()` on `touchstart`, or on any `touchmove` before a pan or pinch has begun (the one that crosses 15 px included), keeps the host from panning, pinching or long-pressing for that touch; the finger's pointer events go on. A passive listener cannot. Once a pan or pinch has begun, its `touchmove`s and `touchend`s are no longer cancelable, and neither is the `touchstart` of a finger that joins it.",
      "A finger panning a scroll container scrolls it with the finger and flings it on lift, decelerating as gpui's touch scrolling does. Touching down anywhere in the window stops the fling, and that touch is no tap.",
      "Two fingers pinching fire `gesturestart`, `gesturechange` and `gestureend` and a Ctrl+`wheel`, as a trackpad pinch does, where `touch-action` allows `pinch-zoom`.",
      "`ontouchstart`, `ontouchmove`, `ontouchend` and `ontouchcancel` exist on elements, `document` and `window` only when a touch screen is present at startup (`navigator.maxTouchPoints` above 0), as in desktop Chrome and Firefox, so `'ontouchstart' in window` reads as on those browsers. `addEventListener` works either way. Constructible.",
    ],
    limitations: [
      "`touchstart` fires after a text field has handled the press: it has taken focus and placed its caret, and cancelling `touchstart` does not undo that, unlike in Chrome. Elsewhere a cancelled `touchstart` keeps focus where it was, clears `:active`, and leaves a range input's thumb and a closed `<select>` as they were.",
      "A finger panning a `<textarea>` or `<sk-editor>` scrolls the page or container around it, not the field.",
      "macOS has no touch input: Macs have no touch screens, so no `TouchEvent` comes from the host there (see Touch hardware). On Linux it comes under Wayland.",
      "`altitudeAngle`, `azimuthAngle` and `touchType` keep their defaults.",
    ],
    related: [
      "pointer-event",
      "pointer-event-pointer-type",
      "navigator-max-touch-points",
      "touch-hardware",
      "virtual-keyboard",
    ],
    aliases: [
      "touch events",
      "Touch",
      "TouchList",
      "touchstart",
      "touchmove",
      "touchend",
      "touchcancel",
      "ontouchstart",
    ],
  }),
  feat(
    "touch-hardware",
    "Touch hardware",
    PART,
    "What capacitive screens, infrared and optical frames, resistive panels and pen digitizers report, and what a page reads when they leave something out.",
    {
      platforms: { windows: PART, macos: NO, linux: PART },
      notes: [
        "Touch hardware differs in what it measures. A capacitive screen usually reports ten contacts, each with a contact box and often pressure. An infrared or optical frame around a large display reports fewer (often two to six, some twenty or more), with a large contact box or none, and no pressure. A resistive panel reports one contact and rarely more than its position. Skathi passes on what the device reports and never fills in what it leaves out; the defaults below are the ones the Pointer Events and Touch Events specs give.",
        "Contacts: `navigator.maxTouchPoints` is the most contacts the touch screens report at once. On Windows it is `SM_MAXIMUMTOUCHES`, the largest number of contacts any digitizer reports (pens included), and `0` unless a touch digitizer is ready, so a pen tablet alone reads `0`, as in Chrome. It is read once and again after Windows reports a device or settings change. Under Wayland it is `10` while the seat has touch and `0` without, because no Wayland protocol says how many contacts a screen tracks. Every contact the system delivers reaches the page: there is no limit of ten anywhere.",
        "`width` and `height`: the contact box in CSS px where the device reports one, `1` where it does not. On Windows that is the touch mask's contact area; an empty box, Windows' default for a device without one and what devices send on lift, counts as none. Under Wayland it is the `wl_touch.shape` ellipse's minor and major axes. `Touch.radiusX` and `radiusY` are half of them, or `0`.",
        "`pressure`: on Windows, the touch mask's pressure, 0 to 1024 scaled to 0 to 1, where the device reports it, `0` on `pointerup`. A device that reports `0` while touching reads `0`. Without pressure (most frames and resistive panels, and Wayland, whose `wl_touch` has none) a finger reads `0.5` while down and `0` otherwise. `Touch.force` is the same pressure, or `0` without one.",
        "`Touch.rotationAngle`: the contact's orientation where the device reports one, in `[0, 90)` with the radii swapped past a quarter turn, `0` otherwise. On Windows it is `POINTER_TOUCH_INFO`'s orientation taken modulo 180, as Chrome does, applied to the contact box; under Wayland the `wl_touch.orientation`.",
        "`tiltX`, `tiltY`, `twist` and `tangentialPressure` are `0` for a finger: no touch screen reports them through Windows or Wayland. `altitudeAngle`, `azimuthAngle` and `touchType` keep their defaults.",
        "Hover: some pen-and-touch digitizers sense a finger above the glass. The web has no hovering finger, so such a finger fires nothing until it touches, and its hovering can never start a contact or leave one down, as in Chrome. `(hover: hover)` and `(any-hover: hover)` follow the mouse, not the touch screen; see the `pointer` media feature for Windows tablets.",
        "Ghost contacts: an older frame may report a contact for a frame or two, or one that jumps. They are delivered as reported; Skathi does not filter them, since a filter would also drop real taps. A contact that ends without a proper lift still ends for the page. It ends with `pointercancel` and `touchcancel` when Windows cancels it (a rejected palm, a device removed while touched), when another window captures it, when its id goes down again before its lift came, when the Wayland seat loses its touch capability, and on `wl_touch.cancel`. It ends with `pointerup` and `touchend` when Windows reports it no longer in contact without the lift message, or delivers the lift of a pointer it can no longer describe.",
        "Palm rejection is the device's and the system's: Windows may cancel a contact the device marked as possibly accidental, and the page then sees `pointercancel`. Skathi does not read `POINTER_FLAG_CONFIDENCE` itself: a device that rejects accidental touches on its own need not report confidence, so its absence does not mean a palm.",
        "Feature-detect rather than assume a phone screen: read `navigator.maxTouchPoints` before relying on two-finger gestures and keep a one-finger way to do the same; treat `width` and `height` of `1` as no contact size; do not scale strokes by `pressure` on touch unless it varies; and use `(any-pointer: coarse)` for hit-target sizes.",
        "macOS: Macs have no touch screens, and Skathi reports none. `navigator.maxTouchPoints` is `0`, `'ontouchstart' in window` is false, no pointer is `\"touch\"` and no `TouchEvent` comes from the host. The trackpad is the mouse: two-finger scrolling is `wheel` with pixel deltas, momentum included; a pinch is `gesturestart`, `gesturechange` and `gestureend` with a Ctrl+`wheel`; a Force Touch press changes the mouse's `pressure`; rotation and smart zoom fire nothing. A tablet pen, and an Apple Pencil through Sidecar where macOS delivers it as tablet events, is `\"pen\"` with pressure and tilt. A third-party touch display's driver gives macOS mouse input, so it arrives as the mouse. `(pointer: fine)`, `(any-pointer: fine)`, `(hover: hover)` and `(any-hover: hover)` match, `coarse` never does. `touch-action` changes nothing there: it applies only to fingers on a touch screen, never to the trackpad or the wheel, as in browsers. `navigator.virtualKeyboard` exists and does nothing.",
        "For code that works on all three platforms: press and drag with pointer events, which cover the mouse, a pen and a finger alike, rather than touch events; take zoom from Ctrl+`wheel` or the `gesture*` events, which a trackpad pinch fires on every platform and two fingers fire on a touch screen; leave scrolling to the host or read `wheel`; and treat touch as an extra, detected with `navigator.maxTouchPoints` or `(any-pointer: coarse)`, never as a requirement.",
        "To report a device's behaviour, run the app with `GPUI_TOUCH_TRACE` set to a file path: each process appends every touch message it receives (Windows `WM_POINTER` or Wayland `wl_touch`) as text to that path with its process id added, so `touch.trace` becomes `touch-1234.trace`. It is off unless set.",
      ],
      limitations: [
        "No touch input on macOS. Raw trackpad contacts (`NSTouch`) are positions on the trackpad, not on the window, and no browser exposes them as touches, so they are not delivered. On Linux touch comes only under Wayland.",
      ],
      related: ["touch-event", "pointer-event-pointer-type", "pointer-event-pressure", "navigator-max-touch-points"],
      aliases: [
        "infrared touch frame",
        "optical touch",
        "resistive touch",
        "capacitive",
        "large-format display",
        "kiosk",
        "palm rejection",
        "ghost touch",
        "radiusX",
        "rotationAngle",
        "force",
      ],
    },
  ),
  feat(
    "inputmode",
    "inputmode",
    PART,
    "Says what kind of text a field takes, which picks the touch keyboard's layout.",
    {
      platforms: { windows: PART, macos: NO, linux: PART },
      notes: [
        "On `<input>`, `<textarea>` and `<sk-editor>`. `text`, `decimal`, `numeric`, `tel`, `search`, `email` and `url` set the Windows touch keyboard's layout through the window's input scope (`IS_NUMBER`, `IS_DIGITS`, `IS_TELEPHONE_FULLTELEPHONENUMBER`, `IS_SEARCH`, `IS_EMAIL_SMTPEMAILADDRESS`, `IS_URL`), as Chrome does on Windows.",
        'On Linux under Wayland, the field\'s kind goes to the compositor\'s input method as the text-input-v3 content purpose: `decimal` is `number`, `numeric` `digits`, `tel` `phone`, `email` and `url` themselves, the rest `normal`; `inputmode` wins over the `type`\'s, `inputmode="text"` included, and `password` is `password`, or `pin` with `inputmode="numeric"`, hidden and sensitive. `spellcheck` becomes its completion and spellcheck hints, `autocorrect` spellcheck, `autocapitalize` its casing hint except in url, email and password fields, and a `<textarea>` is multiline. With text-input-v3 version 2, the compositor is told the page shows the composition in place, and `inputmode="none"` that the page brings its own on-screen input.',
        'The `<input type>` adds its own scope, as in Chrome: `number`, `tel`, `search`, `email`, `url`, and `IS_PRIVATE` for `password`. `type="password" inputmode="numeric"` gets `IS_PRIVATE` and `IS_DIGITS`.',
        "The scopes are set on every Windows machine, with or without a touch screen. Microsoft's Chinese, Japanese and Korean IMEs switch to direct input in an email, URL, number, telephone or password field, as in Chrome; the window goes back to `IS_DEFAULT` when focus leaves the field.",
        '`inputmode="none"` keeps the touch keyboard away when the field is tapped, and puts it away when focus moves into the field or the attribute is set on the focused field.',
        "`search` also makes the confirm key a Search key unless `enterkeyhint` says otherwise. A value HTML does not define is ignored with an advisory.",
      ],
      limitations: [
        "Which layouts the touch keyboard actually offers for each scope is up to Windows.",
        "Which layouts a Linux on-screen keyboard offers is up to it.",
        "macOS has no touch keyboard, so the attribute changes nothing there.",
      ],
      related: ["virtual-keyboard", "touch-event"],
      aliases: ["inputMode", "input mode", "virtual keyboard layout", "touch keyboard layout"],
    },
  ),
  iface("ResizeObserver", PART, "Reports changes to the size of an element.", {
    notes: [OBSERVER_NOTE],
    limitations: [
      "`contentRect`, `contentBoxSize` and `borderBoxSize` all report the border box, and `contentRect` is at `(0, 0)`.",
    ],
    related: ["intersection-observer", "mutation-observer"],
  }),
  iface("IntersectionObserver", PART, "Reports when an element enters or leaves the viewport or an ancestor.", {
    notes: [OBSERVER_NOTE],
    limitations: [
      "Only the `root` clips: a target scrolled out of an inner scroll container but still inside the window reads as intersecting. Pass that container as `root`.",
    ],
    related: ["resize-observer", "mutation-observer"],
  }),
  iface("MutationObserver", PART, "Reports changes to the DOM tree.", {
    notes: ["`childList` and `attributes` are observed."],
    limitations: ["`characterData` is not observed."],
    related: ["resize-observer", "intersection-observer"],
  }),
  iface("Selection", OK, "The range of text the user selected, or the caret position.", {
    related: ["range"],
    aliases: ["getSelection"],
  }),
  iface("Range", PART, "A fragment of the document between two boundary points.", {
    limitations: [
      "A `Range` is static: DOM changes after it was set do not move its boundaries.",
      "`getClientRects()` and `getBoundingClientRect()` leave out text a line clamp or an ellipsis hides. The first read of a text lays the page out again; inside a `mousedown`, `wheel` or `keydown` handler, where that cannot be done, it answers with the box of the text's element.",
    ],
    related: ["selection"],
  }),
  api("contenteditable", "contenteditable", NO, "Lets the user edit an element's content in place.", {
    notes: ["The attribute only makes the element focusable: typing, pasting and IME input change nothing."],
    limitations: [
      "`isContentEditable`, `document.execCommand()` and `document.designMode` do not exist.",
      "Editors built on contenteditable do not work: CodeMirror, ProseMirror, Tiptap, Lexical, Quill, Slate and the like.",
    ],
    workaround:
      "For formatted text use [`<sk-editor>`](/elements/sk-editor/): marks, inline elements as atoms, line blocks and transactions, with IME, undo and the clipboard. For plain text use `<input>` or `<textarea>`.",
    related: ["selection", "input-event"],
    aliases: [
      "contentEditable",
      "isContentEditable",
      "execCommand",
      "designMode",
      "rich text editor",
      "code editor",
      "CodeMirror",
      "ProseMirror",
      "Tiptap",
      "Lexical",
      "Quill",
      "Slate",
    ],
  }),
  method("matchMedia", OK, "Evaluates a media query and reports changes to its result.", {
    aliases: ["window.matchMedia", "MediaQueryList"],
  }),
  api("fullscreen-api", "Fullscreen API", OK, "Shows an element, or the whole window, in full screen.", {
    aliases: ["requestFullscreen", "exitFullscreen", "fullscreenElement", "fullscreen"],
  }),
  api(
    "web-animations",
    "Web Animations",
    OK,
    "Animates elements from script with keyframes and timing, and controls running animations.",
    {
      aliases: ["Animation", "KeyframeEffect", "element.animate", "animate()"],
      related: ["scroll-timeline", "view-timeline", "view-transitions"],
    },
  ),
  iface("ScrollTimeline", OK, "Runs an animation from the position of a scroll container instead of time.", {
    since: "0.15.0",
    notes: [
      "Takes a `source`, the page by default, and an `axis`: `block`, `inline`, `x` or `y`.",
      "Pass it as the `timeline` of `element.animate()`, with `rangeStart` and `rangeEnd` for a part of the scroll.",
      "Each frame draws the values of the scroll position it draws, without running a script.",
    ],
    aliases: ["animation timeline", "rangeStart", "rangeEnd", "CSS.percent", "CSSUnitValue"],
    related: ["view-timeline", "web-animations"],
  }),
  iface("ViewTimeline", OK, "Runs an animation from an element's way through its scroll container.", {
    since: "0.15.0",
    notes: [
      "Takes a `subject`, an `axis`, and an `inset` as CSS text or an array of `CSS.px()` and `CSS.percent()`.",
      "`rangeStart` and `rangeEnd` of `element.animate()` take the names `cover`, `contain`, `entry`, `exit`, `entry-crossing`, `exit-crossing` and `scroll`.",
      'The `offset` of a keyframe takes them too: `"entry 0%"` or `{ rangeName: "entry", offset: CSS.percent(0) }`.',
    ],
    aliases: ["rangeStart", "rangeEnd", "startOffset", "endOffset", "scroll-driven animations"],
    related: ["scroll-timeline", "web-animations", "intersection-observer"],
  }),
  api("view-transitions", "View Transitions", PART, "Animates between two states of the document.", {
    limitations: ["Same-document transitions only, in the main window."],
    related: ["web-animations"],
    aliases: ["document.startViewTransition", "startViewTransition", "::view-transition-*", "ViewTransition"],
  }),
  feat("smooth-scrolling", "Smooth scrolling", OK, "Animates a scroll to its destination instead of jumping.", {
    notes: ["`scrollTo`, `scrollBy`, `scrollIntoView` and `scrollTop`/`scrollLeft` scroll smoothly."],
    related: ["scroll-into-view"],
    aliases: ['behavior: "smooth"', "scroll-behavior: smooth", "scrollTo", "scrollBy", "scrollTop", "scrollLeft"],
  }),
  api("pointer-lock", "Pointer Lock", PART, "Hides the cursor and reports raw mouse movement to one element.", {
    platforms: NOT_ON_LINUX,
    notes: ["Escape always releases it."],
    limitations: ["Unavailable on Wayland."],
    aliases: ["requestPointerLock", "exitPointerLock", "pointerLockElement"],
  }),
  iface("FontFace", OK, "A font face loaded from a URL or binary data, for use in the document.", {
    related: ["document-fonts"],
  }),
  prop("document.fonts", OK, "The document's set of font faces, to add fonts and wait for them to load.", {
    related: ["font-face"],
    aliases: ["FontFaceSet"],
  }),
  iface("XMLSerializer", OK, "Serializes a DOM tree to an XML string.", {
    related: ["dom-parser"],
  }),
  iface("DOMParser", NO, "Parses an HTML or XML string into a document.", {
    related: ["xml-serializer"],
  }),
  api("custom-elements", "Custom elements", NO, "Defines new HTML elements with their own behavior.", {
    notes: [
      "A `customElements` registry exists, so code that probes it works: `get()` returns `undefined`, `getName()` returns `null`, and `define()` and `whenDefined()` fail with `NotSupportedError`. Svelte then sets attributes on `sk-*` tags as plain attributes.",
    ],
    workaround: NO_SHADOW,
    related: ["shadow-dom"],
    aliases: ["customElements", "customElements.define", "CustomElementRegistry", "web components"],
  }),
  api("shadow-dom", "Shadow DOM", NO, "Attaches an encapsulated DOM tree to an element.", {
    workaround: NO_SHADOW,
    related: ["custom-elements"],
    aliases: ["attachShadow", "ShadowRoot", "web components"],
  }),
  method("alert", NO, "Shows a message in a modal dialog.", {
    notes: ["Shows no dialog: it logs an advisory once and returns right away."],
    workaround: DIALOG_WORKAROUND,
    related: DIALOGS.filter((s) => s !== "alert"),
    aliases: ["window.alert"],
  }),
  method("confirm", NO, "Asks the user to confirm or cancel in a modal dialog.", {
    notes: ["Shows no dialog: it logs an advisory once and returns `false`, as if the user canceled."],
    workaround: DIALOG_WORKAROUND,
    related: DIALOGS.filter((s) => s !== "confirm"),
    aliases: ["window.confirm"],
  }),
  method("prompt", NO, "Asks the user for a line of text in a modal dialog.", {
    notes: ["Shows no dialog: it logs an advisory once and returns `null`, as if the user canceled."],
    workaround: DIALOG_WORKAROUND,
    related: DIALOGS.filter((s) => s !== "prompt"),
    aliases: ["window.prompt"],
  }),
  method("window.open", PART, "Opens a URL in a new browsing context.", {
    notes: ["Opens external URLs in the system browser."],
    workaround: "A second window is `<SkWindow>`.",
    aliases: ["open"],
  }),
]);

const FETCH_NOTE = "HTTP/1.1 and HTTP/2, with an HTTP cache and a cookie jar.";
const BODY_NOTE = "Resolves when the headers arrive. `res.body` reads from the network as fast as you take it.";
const STREAM_BODY =
  "A `ReadableStream` body is refused with a `TypeError` by `fetch` and `new Request()`. Collect the chunks into a `Blob` and send that.";
const FETCH = ["fetch", "request", "response", "headers"];
const fetchRelated = (slug: string) => FETCH.filter((s) => s !== slug);

const networking = section("Networking", [
  fn("fetch", OK, "Makes an HTTP request and returns a promise for its response.", {
    notes: [FETCH_NOTE, BODY_NOTE],
    limitations: [STREAM_BODY],
    related: [...fetchRelated("fetch"), "xml-http-request", "abort-controller"],
  }),
  iface("Request", OK, "An HTTP request, as passed to `fetch`.", {
    notes: [FETCH_NOTE],
    limitations: [STREAM_BODY],
    related: fetchRelated("request"),
  }),
  iface("Response", OK, "The response to an HTTP request, with its status, headers and body.", {
    notes: [FETCH_NOTE, "Its body streams from the network, and can be a `ReadableStream` of your own."],
    related: fetchRelated("response"),
  }),
  iface("Headers", OK, "A list of HTTP headers of a request or response.", {
    notes: [FETCH_NOTE],
    related: fetchRelated("headers"),
  }),
  iface("XMLHttpRequest", OK, "Makes an HTTP request with the older event-based API.", {
    notes: ["With upload and download progress."],
    related: ["fetch"],
    aliases: ["XHR"],
  }),
  iface("WebSocket", OK, "A two-way connection to a server over the WebSocket protocol.", {
    related: ["web-socket-stream", "event-source"],
  }),
  iface("WebSocketStream", OK, "A WebSocket connection exposed as readable and writable streams.", {
    related: ["web-socket", "readable-stream"],
  }),
  iface("EventSource", OK, "Receives server-sent events over an HTTP connection.", {
    notes: ["Reconnects with `Last-Event-ID` and the server's `retry`.", "The stream is requested uncompressed."],
    related: ["web-socket"],
    aliases: ["server-sent events", "SSE"],
  }),
  iface("URL", OK, "Parses, builds and normalizes URLs.", {
    limitations: ["`URL.parse()` is missing: check with `URL.canParse()`, then call `new URL()`."],
    related: ["url-search-params", "url-pattern"],
  }),
  iface("URLSearchParams", OK, "Reads and writes the query string of a URL.", {
    related: ["url"],
  }),
  iface("URLPattern", PART, "Matches URLs against a pattern and extracts their parts.", {
    limitations: ["Custom groups use Rust `regex` syntax: lookaround and backreferences are a `TypeError`."],
    related: ["url"],
  }),
  feat("accept-language", "Accept-Language", OK, "The request header that lists the languages the user prefers.", {
    notes: ["Set from `navigator.languages`, weighted as Chrome does."],
    related: ["navigator-languages", "fetch"],
  }),
  method("navigator.sendBeacon", NO, "Sends a small amount of data to a server without waiting for a response.", {
    related: ["fetch"],
    aliases: ["sendBeacon"],
  }),
  prop("navigator.connection", PART, "Reports the type of the network connection and fires `change` when it changes.", {
    notes: [
      '`type` is `"ethernet"`, `"wifi"`, `"cellular"`, `"other"`, `"none"` or `"unknown"`: the same value as `network.type` in [skathi:network](/std/network/), read from the same system state.',
      "`change` fires when `type` changes. `onchange` works as well as `addEventListener`.",
    ],
    limitations: [
      "`effectiveType`, `downlink`, `downlinkMax` and `rtt` are absent: they need measurements of the connection, which Skathi does not make.",
      "`saveData` is absent: it is the user's choice to save data, which is not what the connection's cost says. For a connection billed by use, read `metered` from [skathi:network](/std/network/).",
    ],
    aliases: ["NetworkInformation", "Network Information API", "connection.type", "effectiveType", "saveData"],
  }),
  api("service-workers", "Service workers", NO, "Scripts that intercept a site's network requests, for offline use.", {
    related: ["cache-api"],
    aliases: ["ServiceWorker", "navigator.serviceWorker"],
  }),
  api("cache-api", "Cache API", NO, "Stores request and response pairs for offline use.", {
    related: ["service-workers"],
    aliases: ["Cache", "caches", "CacheStorage"],
  }),
]);

const STREAMS = [
  "readable-stream",
  "writable-stream",
  "transform-stream",
  "byte-length-queuing-strategy",
  "count-queuing-strategy",
];
const streamRelated = (slug: string) => STREAMS.filter((s) => s !== slug);

const streams = section("Streams, binary data and encoding", [
  iface("ReadableStream", PART, "A source of data that can be read in chunks.", {
    notes: ["`ReadableStream.from` is supported."],
    limitations: [
      'Byte streams are not supported: `type: "bytes"` and `getReader({ mode: "byob" })` throw a `TypeError`. Enqueue `Uint8Array` chunks on a default stream instead.',
    ],
    related: streamRelated("readable-stream"),
    aliases: ["ReadableStream.from", "streams"],
  }),
  iface("WritableStream", OK, "A destination that data can be written to in chunks.", {
    related: streamRelated("writable-stream"),
    aliases: ["streams"],
  }),
  iface("TransformStream", OK, "A pair of streams that transforms the chunks written to it.", {
    related: streamRelated("transform-stream"),
    aliases: ["streams"],
  }),
  iface("ByteLengthQueuingStrategy", OK, "A queuing strategy that counts the bytes of each chunk.", {
    related: streamRelated("byte-length-queuing-strategy"),
    aliases: ["queuing strategies"],
  }),
  iface("CountQueuingStrategy", OK, "A queuing strategy that counts chunks.", {
    related: streamRelated("count-queuing-strategy"),
    aliases: ["queuing strategies"],
  }),
  iface("CompressionStream", OK, "Compresses a stream of data with gzip or deflate.", {
    related: ["decompression-stream", "transform-stream"],
  }),
  iface("DecompressionStream", OK, "Decompresses a stream of gzip or deflate data.", {
    related: ["compression-stream", "transform-stream"],
  }),
  iface("TextEncoder", OK, "Encodes a string into UTF-8 bytes.", {
    related: ["text-decoder"],
  }),
  iface("TextDecoder", OK, "Decodes bytes in a text encoding into a string.", {
    related: ["text-encoder"],
  }),
  fn("atob", OK, "Decodes a Base64 string.", {
    related: ["btoa"],
    aliases: ["base64"],
  }),
  fn("btoa", OK, "Encodes a string as Base64.", {
    related: ["atob"],
    aliases: ["base64"],
  }),
  iface("Blob", OK, "Immutable raw data with a MIME type.", {
    related: ["file", "file-reader"],
  }),
  iface("File", OK, "A `Blob` with a file name and a modification time.", {
    related: ["blob", "file-list", "file-reader"],
  }),
  iface("FileList", OK, "The list of files chosen in a file input or dropped on an element.", {
    related: ["file", "input-type-file"],
  }),
  iface("FileReader", OK, "Reads the contents of a `Blob` or `File` asynchronously.", {
    related: ["blob", "file"],
  }),
  iface("FormData", PART, "A set of form fields and files, to send with a request.", {
    limitations: ["`new FormData(form)` throws a `TypeError`: build the entries with `append`."],
    related: ["fetch"],
  }),
  iface("AbortController", OK, "Signals cancellation to one or more operations.", {
    related: ["abort-signal"],
  }),
  iface("AbortSignal", OK, "The signal an `AbortController` passes to the operations it can cancel.", {
    notes: ["`AbortSignal.timeout` and `AbortSignal.any` are supported."],
    related: ["abort-controller"],
    aliases: ["AbortSignal.timeout", "AbortSignal.any"],
  }),
  method("crypto.getRandomValues", OK, "Fills a typed array with cryptographically strong random values.", {
    related: ["crypto-random-uuid", "subtle-crypto"],
    aliases: ["getRandomValues"],
  }),
  method("crypto.randomUUID", OK, "Returns a random version 4 UUID.", {
    related: ["crypto-get-random-values", "subtle-crypto"],
    aliases: ["randomUUID", "uuid"],
  }),
  iface("SubtleCrypto", PART, "Hashes data, derives keys, signs messages and encrypts bytes through `crypto.subtle`.", {
    values: [
      { value: "SHA-1, SHA-256, SHA-384, SHA-512", status: OK, note: "`digest` returns the hash in an ArrayBuffer." },
      { value: "HMAC", status: OK, note: "`sign` and `verify` with any of the four hashes." },
      { value: "PBKDF2, HKDF", status: OK, note: "`deriveBits` and `deriveKey` with a non-extractable raw input key." },
      {
        value: "AES-GCM, AES-CBC, AES-CTR",
        status: OK,
        note: "`encrypt`, `decrypt`, `wrapKey` and `unwrapKey` with 128, 192 or 256 bits. GCM authenticates the ciphertext.",
      },
      {
        value: "AES-KW",
        status: OK,
        note: "`wrapKey` and `unwrapKey` with 128, 192 or 256 bits. The exported bytes must be at least 16 bytes long and a multiple of eight, including for JWK.",
      },
    ],
    notes: [
      "Use `generateKey` for HMAC and AES keys. `importKey` and `exportKey` support raw bytes (`raw` or `raw-secret`) and JSON Web Keys for both.",
      "Available on pages, in workers and in isolates. Small operations can return an already settled promise. PBKDF2 runs off the JavaScript thread.",
    ],
    limitations: [
      "Asymmetric algorithms and the `spki` and `pkcs8` formats are unavailable.",
      "`encapsulateKey`, `encapsulateBits`, `decapsulateKey` and `decapsulateBits` reject with `NotSupportedError`: no algorithm supports them.",
    ],
    related: ["crypto-key", "crypto-get-random-values", "crypto-random-uuid"],
    aliases: ["crypto.subtle", "Web Crypto"],
  }),
  iface("CryptoKey", PART, "A key created by Web Crypto. Its usages control which operations can use it.", {
    notes: [
      "Read `type`, `algorithm`, `extractable` and `usages` to inspect a key. Only extractable keys can be exported or wrapped.",
      "`structuredClone` and worker messages share the underlying key. A non-extractable key stays non-extractable in the receiving context.",
    ],
    limitations: [
      "Only secret keys are supported. Keys cannot be stored in IndexedDB or history state, passed across isolate boundaries, or placed in a transfer list.",
    ],
    related: ["subtle-crypto"],
  }),
]);

const PICKER_NOTE = "Native pickers.";

const storage = section("Storage and files", [
  prop("localStorage", OK, "Key-value string storage that persists across sessions.", {
    notes: ["`localStorage` can be encrypted (`appStorage`)."],
    related: ["session-storage", "indexed-db"],
    aliases: ["Storage", "appStorage", "Web Storage"],
  }),
  prop("sessionStorage", OK, "Key-value string storage that lasts for the session.", {
    related: ["local-storage"],
    aliases: ["Storage", "Web Storage"],
  }),
  api("indexed-db", "IndexedDB", OK, "A transactional database of structured data and files.", {
    related: ["local-storage", "navigator-storage"],
    aliases: ["indexedDB", "IDBFactory", "IDBDatabase"],
  }),
  prop("navigator.storage", OK, "The storage manager: quota, usage and persistence of the app's storage.", {
    related: ["indexed-db"],
    aliases: ["StorageManager"],
  }),
  api(
    "file-system-access",
    "File System Access",
    OK,
    "Opens files and folders on the user's disk through pickers, and reads and writes them through handles.",
    {
      notes: [
        "Restored handles are granted on a user activation without a prompt.",
        "Two Skathi extensions to the picker options: `startIn` also takes an absolute path (a folder, or a file to start in its folder), and `title` sets the dialog's title (`IFileDialog::SetTitle` on Windows, the panel's title and message on macOS, the portal's title on Linux). Browsers ignore `title` and reject a path in `startIn` with a `TypeError` before using the gesture, so retrying without it in the `catch` still opens the picker.",
      ],
      related: ["structured-clone", "input-type-file", "navigator-user-activation"],
      aliases: [
        "showOpenFilePicker",
        "showSaveFilePicker",
        "showDirectoryPicker",
        "FileSystemHandle",
        "FileSystemFileHandle",
        "FileSystemDirectoryHandle",
        "FileSystemWritableFileStream",
      ],
    },
  ),
  el("input-type-file", "<input type=file>", OK, "A form control that lets the user choose files.", {
    notes: [PICKER_NOTE],
    related: ["file-list", "a-download", "file-system-access"],
    aliases: ["file input"],
  }),
  el("a-download", "<a download>", OK, "A link that downloads its target instead of navigating to it.", {
    notes: [PICKER_NOTE],
    related: ["input-type-file"],
    aliases: ["download attribute"],
  }),
  prop("navigator.locks", NO, "Requests named locks to coordinate work across contexts.", {
    aliases: ["Web Locks", "LockManager"],
  }),
]);

const MIC_NOTE = "Microphone, behind the app's permission prompt.";
const MIC_LIMIT = "No camera yet.";
const CAPTURE = ["get-user-media", "media-devices", "media-stream"];
const MEDIA_SESSION_NOTE = "System media controls and media keys (Windows: the media flyout; macOS: Now Playing).";

const graphics = section("Graphics and media", [
  api("canvas-2d", "Canvas 2D", OK, "Draws shapes, text and images on a `<canvas>` from script.", {
    notes: [
      "`<canvas>` is inline by default, as in a browser: in a block, what follows goes beside it, and there is a gap of a few pixels below, for the descenders of its line. `display: block` puts it on its own and removes the gap; a flex or grid item and an absolutely positioned one need nothing.",
    ],
    related: ["offscreen-canvas", "path2d", "image-data"],
    aliases: ["CanvasRenderingContext2D", "getContext('2d')", "<canvas>"],
  }),
  iface("OffscreenCanvas", OK, "A canvas that is not attached to the document.", {
    notes: [
      '`getContext("2d")` and `getContext("webgpu")`; `convertToBlob` and `transferToImageBitmap` work with either.',
    ],
    related: ["canvas-2d", "webgpu"],
  }),
  iface("Path2D", OK, "A reusable path for a 2D canvas context.", {
    slug: "path2d",
    related: ["canvas-2d"],
  }),
  iface("ImageData", OK, "The raw RGBA pixels of an area of a canvas.", {
    related: ["canvas-2d", "image-bitmap"],
  }),
  iface("ImageBitmap", OK, "A decoded image that can be drawn on a canvas without delay.", {
    related: ["create-image-bitmap", "image-data"],
  }),
  fn("createImageBitmap", PART, "Decodes an image source into an `ImageBitmap`.", {
    limitations: [
      "The options argument (`resizeWidth`, `resizeHeight`, `imageOrientation`, `premultiplyAlpha` and the rest) is ignored. Scale with `drawImage` on an `OffscreenCanvas`.",
      "Images are decoded on the UI thread. A picked file and a `blob:` URL are read off it; a Blob in memory, an `ArrayBuffer` or an `<img>` is read on it too.",
    ],
    related: ["image-bitmap"],
  }),
  iface("DOMMatrix", PART, "A 2D or 3D transformation matrix.", {
    limitations: [
      '`new DOMMatrix("rotate(45deg)")` and `setMatrixValue()` throw a `TypeError`: CSS transform strings are not parsed. Pass 6 or 16 numbers, or chain `translate`, `rotate` and `scale`.',
    ],
    related: ["dom-point"],
  }),
  iface("DOMPoint", OK, "A 2D or 3D point.", {
    related: ["dom-matrix"],
  }),
  api("webgpu", "WebGPU", PART, "Renders and computes on the GPU.", {
    notes: [
      "The runtime includes the official `@webgpu/types` declarations. Read `adapter.features` to discover this GPU's capabilities and pass the features your shader needs in `requiredFeatures`.",
      "Windows (DirectX 12), macOS (Metal) and Linux (Vulkan) can report `depth-clip-control`, `depth32float-stencil8`, `texture-compression-bc`, `texture-compression-bc-sliced-3d`, `timestamp-query`, `indirect-first-instance`, `shader-f16`, `rg11b10ufloat-renderable`, `bgra8unorm-storage`, `float32-filterable`, `float32-blendable`, `dual-source-blending`, `primitive-index`, `subgroups` and `texture-component-swizzle`. Availability depends on the GPU and driver.",
      'On Windows, `shader-f16`, `subgroups` and the native features that need shader model 6 are offered only when WGSL compiles with DXC: with a `dxcompiler.dll` beside the exe, or under `sk dev`. By default WGSL compiles with FXC at shader model 5.1. `"windows": { "shaderModel": "6.5" }` in sk.config.json offers the features up to that shader model without a DXC, for apps whose shaders are precompiled. See [Shader models on Windows](/guides/gpu-shaders/#shader-models-on-windows).',
      "Metal and Vulkan can additionally report `texture-compression-etc2`, `texture-compression-astc`, `texture-compression-astc-sliced-3d` and `clip-distances`. Either sliced-3D feature also enables its base compression feature.",
      '`createShaderModule()` runs WGSL the app has as a string: shaders made at run time, code from the web, experiments. Each pipeline compiles its WGSL when it is created; its layout is `"auto"` or written by hand, and so are the struct offsets of its buffers. For the shaders an app ships, write them in Slang and import them: the build checks them and derives the bind groups and struct layouts, [`loadShader()`](/std/load-shader/) binds by name, and a published app can create the pipelines from precompiled blobs. See [GPU shaders](/guides/gpu-shaders/).',
      "A [worker](/guides/workers/#webgpu-in-a-worker) has `navigator.gpu` with everything that needs no window: adapters, devices, buffers and mapping, compute and render passes to textures, render bundles, query sets and imported `.slang` shaders. Its `requestDevice()` gets a device of its own on the page's adapter, with its own queue, errors and loss; results reach the page as a transferred `ArrayBuffer` or `ImageBitmap`.",
    ],
    values: [
      {
        value: "createRenderBundleEncoder()",
        status: OK,
        since: "0.5.0",
        note: "With `executeBundles()`. A bundle replays the same draws as the pass would, and can be executed again in later passes.",
      },
      {
        value: "createQuerySet()",
        status: OK,
        since: "0.5.0",
        note: "Occlusion queries (`occlusionQuerySet`, `beginOcclusionQuery()`, `endOcclusionQuery()`) and timestamp queries (`timestampWrites` on render and compute passes), read with `resolveQuerySet()`.",
      },
      {
        value: "timestamp-query",
        status: OK,
        since: "0.5.0",
        note: "An optional feature: request it in `requiredFeatures`. Timestamps are in nanoseconds.",
      },
      {
        value: "Hardware-backed optional features",
        status: OK,
        since: "0.9.0",
        note: "Read `adapter.features` and pass the capabilities you need in `requiredFeatures`. `device.features` includes the core feature, the requested features and their dependencies. An unsupported requirement rejects the device request. Through 0.8.5 the adapter offers only the core feature and, where available, `timestamp-query`.",
      },
      {
        value: "importExternalTexture()",
        status: PART,
        since: "0.9.0",
        note: "DirectX 12 and Metal bind an HTML video element or VideoFrame to a WGSL `texture_external`. A video element import lasts through the current task. A VideoFrame import stays valid until the frame closes.",
      },
      {
        value: "copyExternalImageToTexture() with video",
        status: OK,
        since: "0.9.0",
        note: "Video elements and VideoFrames support source rectangles, flipY and destination mip and layer selection. Windows uses a GPU copy between compatible decoder and device, macOS wraps IOSurface-backed decoder buffers, and Linux uploads GStreamer's BGRA frames.",
      },
      {
        value: "VideoFrame",
        status: PART,
        since: "0.9.0",
        note: "Capture a video element or an image, or construct a frame from packed RGBA, RGBX, BGRA or BGRX bytes. A frame retains its picture across playback and seeks. Times are in microseconds. Clones close independently.",
      },
      {
        value: "drawIndirect()",
        status: OK,
        since: "0.5.0",
        note: "With `drawIndexedIndirect()`, on render passes and render bundle encoders.",
      },
      {
        value: "createRenderPipelineAsync()",
        status: OK,
        since: "0.5.0",
        note: "With `createComputePipelineAsync()`. The pipeline is created off the JS thread; a bad shader or descriptor rejects with a `GPUPipelineError` whose `reason` is `validation` or `internal`.",
      },
      {
        value: "pushDebugGroup()",
        status: OK,
        since: "0.5.0",
        note: "With `popDebugGroup()` and `insertDebugMarker()` on command encoders, passes and render bundle encoders. Unbalanced groups are validation errors. A bundle's groups are checked but not recorded.",
      },
      {
        value: "setImmediates()",
        status: PART,
        since: "0.5.0",
        note: "Immediate data for `var<immediate>`, sized by the pipeline layout's `immediateSize`. `limits.maxImmediateSize` is 64 unless requested higher, up to the adapter's. On Windows the `var<immediate>` must be a struct: wgpu's HLSL output rejects other types, and pipeline creation fails with an internal error.",
      },
      {
        value: "label",
        status: OK,
        since: "0.5.0",
        note: "Every object has a readable, writable `label`, starting as the descriptor's.",
      },
      {
        value: "onuncapturederror",
        status: OK,
        since: "0.5.0",
        note: 'The same events as `addEventListener("uncapturederror", …)`. An error that no listener cancels with `preventDefault()` is printed as a console warning, once per message.',
      },
      {
        value: "device.adapterInfo",
        status: OK,
        since: "0.5.0",
        note: "With `subgroups` enabled, the device reports the adapter's subgroup size range. The default range is 4 to 128.",
      },
      {
        value: "navigator.gpu.wgslLanguageFeatures",
        status: OK,
        since: "0.5.0",
        note: "The WGSL language extensions the shader compiler implements: `readonly_and_readwrite_storage_textures`, `packed_4x8_integer_dot_product`, `pointer_composite_access`, `immediate_address_space` and `texture_and_sampler_let`.",
      },
      {
        value: "textureBindingViewDimension",
        status: OK,
        since: "0.5.0",
        note: "`createTexture()` accepts it. A texture reads `undefined` on a `core-features-and-limits` device, which Windows, macOS and Linux provide on GPUs that meet WebGPU's defaults.",
      },
      {
        value: "texture-component-swizzle",
        status: OK,
        since: "0.12.0",
        note: "An optional feature: request it in `requiredFeatures`, then pass `swizzle` (four of `r`, `g`, `b`, `a`, `0`, `1`) to `createView()`. A swizzled view cannot be a storage binding or a render attachment.",
      },
      {
        value: "GPUTextureUsage.TRANSIENT_ATTACHMENT",
        status: OK,
        since: "0.5.0",
      },
      {
        value: "maxBindGroupsPlusVertexBuffers",
        status: OK,
        since: "0.5.0",
        note: "With `maxImmediateSize` and the per-stage `maxStorageBuffersInVertexStage`, `maxStorageBuffersInFragmentStage`, `maxStorageTexturesInVertexStage` and `maxStorageTexturesInFragmentStage`. A device raises the per-shader-stage limits to the largest requested per-stage value, and the per-stage limits to match.",
      },
      {
        value: "wgpu native features",
        status: OK,
        since: "0.12.0",
        note: "Beyond the standard names, `adapter.features` lists the native features of wgpu, the GPU library under WebGPU, as `wgpu-…` names, plus `immediates`. Request one in `requiredFeatures` like any other; a feature that needs another brings it along. A member, enum value or method that belongs to a feature is a `TypeError` on a device without it. The runtime types declare all of them. Availability depends on the GPU and driver.",
      },
      {
        value: "Native texture formats and copies",
        status: OK,
        since: "0.12.0",
        note: '`wgpu-texture-format-16-bit-norm` adds `r16unorm`, `r16snorm`, `rg16unorm`, `rg16snorm`, `rgba16unorm` and `rgba16snorm`. `wgpu-texture-format-nv12` and `wgpu-texture-format-p010` add the two-plane video formats: 2D, one mip level, each plane written with `writeTexture()` or a copy that names `aspect: "plane-0"` or `"plane-1"`, and read through a view with that aspect. A native format or a plane aspect on a device without its feature throws a `TypeError`, as WebGPU does for its own optional formats. `wgpu-texture-adapter-specific-format-features` gives each format what this GPU allows instead of the WebGPU minimum. `wgpu-unrestricted-bytes-per-row` lifts the 256-byte row alignment of buffer–texture copies. `wgpu-texture-atomic` adds the `"atomic"` storage access for `r32uint` and `r32sint` (WGSL `textureAtomicAdd` and the rest), and `wgpu-texture-int64-atomic` the `r64uint` format.',
      },
      {
        value: "Native shader features",
        status: OK,
        since: "0.12.0",
        note: "`wgpu-shader-i16` (`enable wgpu_int16;`), `wgpu-shader-int64` (`i64`, `u64`), `wgpu-shader-int64-atomic-min-max` and `wgpu-shader-int64-atomic-all-ops` (64-bit atomics on storage buffers), `wgpu-shader-barycentrics` (`@builtin(barycentric)`), `wgpu-shader-per-vertex` (`enable wgpu_per_vertex;`, `@interpolate(per_vertex)`), `wgpu-shader-early-depth-test` (`@early_depth_test(force)`), `wgpu-memory-decoration-coherent` (`@coherent` storage), `wgpu-vertex-writable-storage` (storage writes in vertex shaders) and `wgpu-mappable-primary-buffers` (`MAP_READ` or `MAP_WRITE` together with other usages).",
      },
      {
        value: "Native pipeline and sampler options",
        status: OK,
        since: "0.12.0",
        note: '`wgpu-polygon-mode-line` adds `primitive.polygonMode: "line"`, and `wgpu-conservative-rasterization` `primitive.conservative: true`. `wgpu-address-mode-clamp-to-border` adds the `"clamp-to-border"` address mode with a sampler `borderColor` of `"transparent-black"`, `"opaque-black"` or `"opaque-white"`; `wgpu-address-mode-clamp-to-zero` adds `borderColor: "zero"`. `wgpu-multiview` adds `multiviewMask` to render pipelines, passes and bundle encoders, one bit per array layer, and WGSL `@builtin(view_index)`; `wgpu-selective-multiview` allows masks that skip layers. A mask that names a view at or above `maxMultiviewViewCount` throws a `TypeError`.',
      },
      {
        value: "Native commands",
        status: OK,
        since: "0.12.0",
        note: "`wgpu-clear-texture` adds `encoder.clearTexture(texture, range)`. `wgpu-timestamp-query-inside-encoders` adds `encoder.writeTimestamp(querySet, index)`, and `wgpu-timestamp-query-inside-passes` the same method on compute and render passes. `wgpu-multi-draw-indirect-count` adds `multiDrawIndirectCount()` and `multiDrawIndexedIndirectCount()` to render passes: the draw count comes from a GPU buffer, up to `maxCount`, at a `countOffset` that is a multiple of 4. Each method throws a `TypeError` on a device without its feature, and a `clearTexture()` range outside the texture is a validation error.",
      },
      {
        value: "Binding arrays",
        status: OK,
        since: "0.12.0",
        note: "`wgpu-texture-binding-array` lets a texture or sampler layout entry take a `count`, `wgpu-storage-resource-binding-array` with it a storage texture entry, and a bind group entry then takes an array of texture views or of samplers; `count` on a buffer or external texture entry is a `TypeError`. WGSL declares `binding_array<T, N>` after `enable wgpu_binding_array;`. Indexing with a value that differs between invocations needs `wgpu-sampled-texture-and-storage-buffer-array-non-uniform-indexing` or `wgpu-storage-texture-array-non-uniform-indexing`, and an array with unbound tail elements `wgpu-partially-bound-binding-array`. The limits are `maxBindingArrayElementsPerShaderStage` and `maxBindingArraySamplerElementsPerShaderStage`.",
      },
      {
        value: "Ray queries",
        status: OK,
        since: "0.12.0",
        note: "`wgpu-ray-query` adds `device.createBlas()` and `device.createTlas()`, `tlas.setInstance()`, `encoder.buildAccelerationStructures()`, the `accelerationStructure` layout entry and the `BLAS_INPUT` buffer usage. A BLAS holds triangle or AABB geometry. WGSL traces rays with `enable wgpu_ray_query;` and `ray_query`. `wgpu-extended-acceleration-structure-vertex-formats` lets a BLAS take `float32x2`, `float16x2`, `float16x4`, `snorm16x2` and `snorm16x4` vertices, and `wgpu-acceleration-structure-binding-array` arrays of TLASes. `blas.destroy()` and `tlas.destroy()` let go of them, as `device.destroy()` does: the memory is freed once no recorded command or bind group holds them, and any later use is a validation error. A `maxInstances` above `maxTlasInstanceCount` is a validation error and gives an invalid TLAS. Ray tracing pipelines are not offered.",
      },
      {
        value: "Mesh shaders",
        status: OK,
        since: "0.12.0",
        note: "`wgpu-mesh-shader` adds `device.createMeshPipeline()` and `createMeshPipelineAsync()`, which take `mesh` and an optional `task` stage in place of `vertex` and return a `GPURenderPipeline`, and the render pass methods `drawMeshTasks()`, `drawMeshTasksIndirect()`, `multiDrawMeshTasksIndirect()` and `multiDrawMeshTasksIndirectCount()`. WGSL needs `enable wgpu_mesh_shader;`. `wgpu-mesh-shader-multiview` lets a mesh pipeline take a `multiviewMask`, up to `maxMeshMultiviewViewCount` views; without it the mask is a `TypeError`. The `maxTask…` and `maxMesh…` limits describe the GPU.",
      },
    ],
    limitations: [
      "On Vulkan, use `copyExternalImageToTexture` with a regular sampled texture. The Vulkan backend in wgpu 31 rejects external texture imports with `NotSupportedError`.",
      "Video imports and external copies support sRGB. The system player supplies no CORS metadata for remote HTTP media, so reading those video frames raises `SecurityError`. Local assets, data URLs and local media streams can supply frames.",
      "A worker has no `GPUCanvasContext`, `importExternalTexture()`, `GPUExternalTexture` or `VideoFrame`, and its `copyExternalImageToTexture()` takes an `ImageBitmap` or an `ImageData` only.",
      "On DirectX 12, a draw from `multiDrawIndirectCount()` gives `@builtin(vertex_index)` and `@builtin(instance_index)` without the draw's first vertex and first instance. Read the vertices from a vertex buffer, which does honour them.",
      "On DirectX 12, a mesh pipeline fails to compile when its task payload struct has a vector member: keep the payload to scalars. `@builtin(view_index)` reads 0 in the fragment stage of a mesh pipeline; read it in the mesh stage and pass it on as a `@per_primitive` value.",
      "On DirectX 12, a shader whose invocations may write the same texel of a storage texture taken from a binding array can fail to compile with error X3694: give each invocation its own texel.",
      "The acceleration structure API has no BLAS compaction, and wgpu's pipeline statistics queries (which wgpu 31 does not report on DirectX 12), ray tracing pipelines, ray hit vertex return and mesh shader points are not offered.",
    ],
    related: ["offscreen-canvas", "webgl", "webgl-2", "web-workers"],
    aliases: [
      "navigator.gpu",
      "GPU",
      "GPUDevice",
      "getContext('webgpu')",
      "GPURenderBundle",
      "GPUQuerySet",
      "GPUPipelineError",
      "GPUBlas",
      "GPUTlas",
      "createMeshPipeline",
    ],
  }),
  api("webgl", "WebGL", GONE, "Renders 3D graphics on a canvas with an OpenGL ES 2.0 API.", {
    notes: ["`getContext('webgl')` returns `null`."],
    workaround: "Use WebGPU.",
    related: ["webgpu", "webgl-2"],
    aliases: ["WebGLRenderingContext", "getContext('webgl')"],
  }),
  api("webgl-2", "WebGL 2", GONE, "Renders 3D graphics on a canvas with an OpenGL ES 3.0 API.", {
    notes: ["`getContext('webgl')` returns `null`."],
    workaround: "Use WebGPU.",
    related: ["webgpu", "webgl"],
    aliases: ["WebGL2RenderingContext", "getContext('webgl2')"],
  }),
  api("web-audio", "Web Audio", PART, "Processes and synthesizes audio in a graph of nodes.", {
    notes: [
      "Multichannel graphs follow the spec: `channelCount`, `channelCountMode` and `channelInterpretation` on every node, with the speaker up- and down-mix rules for mono, stereo, quad and 5.1 and discrete mixing otherwise, up to 32 channels.",
      "`destination.maxChannelCount` is the output device's channel count. Raising `destination.channelCount` (up to it) plays each channel on its speaker, so a 5.1 or 7.1 graph plays as such on a 5.1 or 7.1 device; a narrower destination is mixed up onto the device's layout.",
      "`ChannelSplitterNode`, `ChannelMergerNode` and decoded `AudioBuffer`s keep their real channel counts.",
      "`BiquadFilterNode` filters up to 32 channels. A `MediaStreamAudioDestinationNode` starts in stereo and carries up to 32 channels when its `channelCount` is increased.",
      "`createMediaElementSource(element)` routes audio from an `<audio>` or `<video>` element through the graph. Connect the graph to `context.destination` to hear it.",
      "`DelayNode`, `WaveShaperNode`, `DynamicsCompressorNode`, `ConvolverNode` and `PeriodicWave` are there. Every node and `AudioBuffer` can be made by its constructor, `new GainNode(context, options)`, as well as by the factory on the context, and answers its `context`. `ConstantSourceNode`, `IIRFilterNode` and `OfflineAudioContext` are there too, and contexts and nodes are `EventTarget`s (`statechange`, `ended`, `complete`). A `ConvolverNode` takes mono, stereo and four-channel impulse responses and adds no latency.",
      "`suspend()` stops rendering and `currentTime`; `resume()` goes on from the same time.",
      "On a machine with no audio output a context runs silently, as in a browser: `currentTime` moves, sources end and analysers and worklets see the signal. It moves to a device when the system gets a default output. A device chosen with `setSinkId()` that is gone is still an error.",
    ],
    limitations: [
      "`OfflineAudioContext` renders in one piece: `suspend(time)` and `resume()` reject with `NotSupportedError`. Scheduled starts, stops and parameter changes land on the 128-frame block they fall in. It is an `instanceof AudioContext`.",
      "A `ConstantSourceNode` or any other node cannot be connected to an `AudioParam`. An `IIRFilterNode` filters at most 2 channels.",
      "A feedback loop needs a `DelayNode` in it, as in the spec, but the delay of a node in a loop is at least 1024 frames (about 21 ms at 48 kHz), not 128. Outside a loop any `delayTime` down to 0 is exact.",
      "`AudioParam` values are applied once per frame and smoothed, so `delayTime` glides to a new value and audio-rate modulation of a parameter is not possible.",
      "`DynamicsCompressorNode` follows the spec's parameters, look-ahead and make-up gain, but its knee and release curves are not Chromium's, so the same settings sound slightly different.",
      "A `PeriodicWave` keeps at most 1023 partials.",
      "`statechange` fires after the promise of `suspend()`, `resume()` or `close()` has resolved, and once after a context is made, which starts running.",
      "`fftSize` above 4096 throws a `TypeError`.",
      "`PannerNode` and `StereoPannerNode` accept up to two input channels. A larger `channelCount` throws `NotSupportedError`.",
      "On macOS, routing a media element through Web Audio requires file-based media, including files served over HTTP. AVFoundation audio mixes do not support HTTP Live Streaming (HLS) playlists.",
    ],
    related: ["get-user-media", "spatial-audio", "audio-worklet"],
    aliases: ["AudioContext", "AudioNode", "channelCount", "maxChannelCount", "5.1", "7.1", "surround"],
  }),
  api(
    "audio-worklet",
    "AudioWorklet",
    PART,
    "Runs custom audio processing written in JavaScript inside a Web Audio graph.",
    {
      since: "0.7.0",
      notes: [
        "Experimental. `audioContext.audioWorklet.addModule(url)` loads a file of `AudioWorkletProcessor` classes, and `new AudioWorkletNode(context, name, options)` makes a node that runs one, with `parameters`, a `port` in both directions, `processorOptions` and the `processorerror` event. The [audio worklets guide](/guides/audio-worklets/) has an example and the Rust alternative.",
        "The processors of a context run on one thread with a JavaScript VM of its own. Its scope has the language, `AudioWorkletProcessor`, `registerProcessor`, `sampleRate`, `currentFrame`, `currentTime` and a `console`.",
        'Import the file with `?worklet`, or pass `new URL("./file.ts", import.meta.url)` to `addModule()`: the build bundles the file and what it imports into one script.',
      ],
      limitations: [
        "A node has at most one input and one output. The input has two channels, the output two or one (`outputChannelCount`).",
        "A node's output reaches the graph at least 256 frames later than in a browser, and later still after its processor has fallen behind.",
        "A parameter has one value for each block: `parameters.name` always has length 1.",
        "Messages and `processorOptions` are copied and never transferred: numbers, strings, booleans, `null`, `undefined`, arrays, plain objects, `ArrayBuffer`s and typed arrays. Anything else throws `DataCloneError`. A processor's port has `postMessage` and `onmessage` only; the node's port is an `EventTarget` named `AudioWorkletPort`.",
        "A worklet file has no `fetch`, timers or `import()`.",
        'On Windows and Linux, [Mini AOT](/guides/aot/#what-you-ship) embeds worklets in the published executable with `"publishSingleFile": true`. Otherwise, ship each `*.worklet.image.dll` on Windows or `*.worklet.image.so` on Linux beside the executable. Keep the signed `*.worklet.image.dylib` in the macOS app bundle.',
        "`OfflineAudioContext` has no worklet: `addModule()` rejects with `NotSupportedError`.",
      ],
      related: ["web-audio"],
      aliases: ["AudioWorkletNode", "AudioWorkletProcessor", "registerProcessor", "addModule", "audioWorklet"],
    },
  ),
  api(
    "spatial-audio",
    "Spatial audio",
    PART,
    "Renders `PannerNode`s as Windows Sonic, Dolby Atmos or DTS audio objects.",
    {
      since: "0.4.0",
      skathiOnly: true,
      platforms: { windows: OK, macos: PLAN, linux: PLAN },
      notes: [
        "`panner.panningModel = 'spatial'` hands the panner to the system's spatial sound renderer (`ISpatialAudioClient`) as a dynamic audio object: the renderer gets its signal before panning, its position relative to the listener and its distance and cone gain, and does the 3D rendering itself.",
        "The rest of the graph plays in the renderer's static bed, up to 7.1.4, on the device `setSinkId()` chose.",
        "Dolby Atmos for Headphones ignores the position of dynamic objects, so on that format Skathi pans each `'spatial'` panner across the 7.1.4 bed itself, between the two nearest speakers of a layer and between ear level and the heights by elevation.",
        "`audioContext.spatialAudio` reports `{ active, requested, format, maxObjects, objectsInUse, reason }`. `format` names the renderer (`windows-sonic`, `dolby-atmos-headphones`, `dolby-atmos-home-theater`, `dolby-atmos-speakers`, `dts-headphone-x`, `dts-x-ultra`, `dts-x-home-theater`).",
        "A context switches to the spatial renderer when its first panner asks for `'spatial'`. Contexts without one play through the ordinary output, as in a browser.",
      ],
      limitations: [
        "Windows only, and only with a spatial sound format on for the device (Sound settings › Spatial sound). Without one, on macOS and Linux, and when the renderer fails, `'spatial'` panners render with HRTF and `spatialAudio.reason` says why; the reason is also logged once.",
        "The renderer has a limited number of objects (`spatialAudio.maxObjects`, often 15 to 32, shared with other apps; Skathi asks for at most 64). Panners past the limit, or whose object the renderer takes back, render with HRTF.",
        "An object leaves the graph at its panner. The `GainNode`s between the panner and the destination still scale it (the loudest path counts), and `suspend()` and a panner connected to no destination silence it, but other nodes after the panner (filters, analysers, stream destinations) do not see its sound. Put effects before the panner.",
        "A stereo input is mixed to mono for its object.",
        "Off with the `spatial-audio` Cargo feature off; `'spatial'` is then an invalid value and ignored.",
      ],
      related: ["web-audio"],
      aliases: [
        "panningModel",
        "spatialAudio",
        "Windows Sonic",
        "Dolby Atmos",
        "DTS",
        "ISpatialAudioClient",
        "audio objects",
        "3D audio",
      ],
    },
  ),
  method("getUserMedia", PART, "Asks for access to a camera or microphone and returns a media stream.", {
    notes: [MIC_NOTE],
    limitations: [MIC_LIMIT],
    related: CAPTURE.filter((s) => s !== "get-user-media"),
    aliases: ["navigator.mediaDevices.getUserMedia"],
  }),
  iface("MediaDevices", PART, "Access to the connected cameras and microphones.", {
    notes: [MIC_NOTE],
    limitations: [MIC_LIMIT],
    related: CAPTURE.filter((s) => s !== "media-devices"),
    aliases: ["navigator.mediaDevices", "enumerateDevices"],
  }),
  iface("MediaStream", PART, "A stream of audio or video tracks.", {
    notes: [MIC_NOTE],
    limitations: [MIC_LIMIT],
    related: CAPTURE.filter((s) => s !== "media-stream"),
    aliases: ["MediaStreamTrack"],
  }),
  el("video", "<video>", PART, "Embeds a video player in the document.", {
    notes: [
      "Plays.",
      "It is inline by default, as in a browser: in a block, what follows goes beside it, and there is a gap of a few pixels below, for the descenders of its line. `display: block` puts it on its own and removes the gap; a flex or grid item and an absolutely positioned one need nothing.",
    ],
    limitations: ["`drawImage(video)` on a canvas draws nothing yet."],
    related: ["canvas-2d"],
    aliases: ["HTMLVideoElement"],
  }),
  el("sk-surface", "<sk-surface>", PART, "Shows frames that native code renders, composited like any other element.", {
    since: "0.4.0",
    skathiOnly: true,
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "The embedding program presents frames to the surface named by the `name` attribute: `skathi::surface(name)` in Rust, from any thread. The newest frame wins; the element picks it up on its next paint, and only while it is visible.",
      "On Windows a frame can be a D3D11 or D3D12 texture on the renderer's own device (copied on the GPU, after a GPU wait on the producer's fence for D3D12), or a shared texture from another device, API (D3D11, D3D12, Vulkan) or process, synchronised with a keyed mutex or a shared fence. On macOS it can be a Metal texture on the renderer's device (copied after a GPU wait on the producer's `MTLSharedEvent`), an IOSurface from another device or process, or a CVPixelBuffer (BGRA, or 4:2:0 converted on the GPU). CPU BGRA frames work on every platform.",
      "`object-fit` (default `contain`), `object-position`, `border-radius`, `overflow` clipping, transforms, opacity and z-order apply as on `<video>`. The box is 300 × 150 unless CSS sizes it.",
      "`surfaceresize` reports the painted content box in physical pixels (`width`, `height`, `devicePixelRatio`), so the producer can render at the size shown. `surfaceready` fires when the first frame shows, `surfacelost` when the frame goes (`reason`: `cleared` or `device`).",
      "`surfacedisplaychange` reports the screen's `headroom` and `potentialHeadroom` (1 is SDR white), `refreshRate`, `sdrWhiteNits`, `hdr` and `variableRefresh`. `hdrCapable` reports whether the display supports HDR, even when disabled, or `null` if unknown. `outputHdr` says whether the window draws HDR now.",
      "A press focuses the surface unless it has the `nofocus` attribute, and `requestPointerLock()` works on it. The embedding program can hear its keys, pointer and wheel in Rust, ahead of the page.",
    ],
    limitations: [
      "On Linux frames are CPU only: its GPU path (dmabuf) is not there yet, and `surfacedisplaychange` does not fire.",
      "Alpha is straight, not premultiplied. Frames are BGRA8, or half-float RGBA on a surface set to `Rgba16Float`: clipped at SDR white in a standard window, and up to the element's `dynamic-range-limit` in a window drawing HDR (Windows and macOS).",
    ],
    related: ["video", "canvas-2d"],
    aliases: [
      "native surface",
      "shared texture",
      "D3D11 texture",
      "D3D12 texture",
      "Metal texture",
      "IOSurface",
      "CVPixelBuffer",
      "Vulkan",
      "mpv",
      "external renderer",
    ],
  }),
  prop("navigator.mediaSession", OK, "Shows what the app is playing in the system's media controls.", {
    platforms: NOT_ON_LINUX,
    notes: [MEDIA_SESSION_NOTE],
    related: ["media-metadata"],
    aliases: ["MediaSession", "media keys", "Now Playing"],
  }),
  iface("MediaMetadata", OK, "The title, artist, album and artwork of the media being played.", {
    platforms: NOT_ON_LINUX,
    notes: [MEDIA_SESSION_NOTE],
    related: ["navigator-media-session"],
  }),
  iface("MediaRecorder", NO, "Records a media stream to a file.", {
    related: ["media-stream"],
  }),
  api("webcodecs", "WebCodecs", PART, "Represents media frames and provides codec interfaces.", {
    since: "0.9.0",
    aliases: ["VideoFrame", "VideoEncoder", "VideoDecoder", "AudioEncoder", "AudioDecoder"],
    notes: [
      "`VideoFrame` captures a video element, image source or packed RGBA/BGRA buffer for WebGPU. It exposes dimensions, a timestamp, duration, `clone()` and `close()`.",
    ],
    related: ["webgpu", "video"],
  }),
  api("webrtc", "WebRTC", NO, "Real-time peer-to-peer audio, video and data connections.", {
    aliases: ["RTCPeerConnection", "RTCDataChannel"],
  }),
]);

const LANGUAGE_NOTE = "The system's language preferences.";
const BADGE_NOTE = "Windows: a badge on the taskbar button; macOS: the Dock icon's badge.";
const SHARE_NOTE = "The system share sheet; text, URLs and files.";
const NOT_PLANNED_DEVICES = ["vibration", "web-bluetooth", "webusb", "webhid", "web-serial"];
const deviceRelated = (slug: string) => NOT_PLANNED_DEVICES.filter((s) => s !== slug);

const systemIntegration = section("System integration", [
  prop("navigator.language", OK, "The user's preferred language.", {
    notes: [LANGUAGE_NOTE],
    related: ["navigator-languages", "accept-language"],
  }),
  prop("navigator.languages", OK, "The user's preferred languages, most preferred first.", {
    notes: [LANGUAGE_NOTE],
    related: ["navigator-language", "accept-language"],
  }),
  prop("navigator.maxTouchPoints", PART, "How many touch contacts the device reports at once.", {
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "On Windows, it is the most contacts any digitizer reports (`SM_MAXIMUMTOUCHES`), and `0` without a touch digitizer that is ready, also with only a pen tablet, as in Chrome. It is read again after Windows reports a device or settings change, so plugging in or removing a touch screen changes it.",
      "On Linux under Wayland, it is `10` while the seat has a touch capability and `0` without one, followed as the compositor adds or removes it. No Wayland protocol says how many contacts a screen tracks, and the input devices themselves are not readable by an app, so this is Chromium's fixed figure for Wayland.",
      "On macOS it is always `0`, as in browsers there: Macs have no touch screens, the trackpad is the mouse, and a touch display's driver gives macOS mouse input.",
    ],
    limitations: [],
    related: ["pointer-event-pointer-type", "touch-hardware"],
  }),
  api(
    "virtual-keyboard",
    "VirtualKeyboard API",
    PART,
    "Shows and hides the on-screen keyboard and reports where it covers the window.",
    {
      platforms: { windows: PART, macos: NO, linux: PART },
      notes: [
        "On Linux under Wayland, the compositor raises its on-screen keyboard for a focused text field through text-input-v3, deciding for itself whether to (GNOME, for one, only after touch input). A tap that asks for the keyboard, or `show()`, sends the compositor's `show_input_panel` where it offers text-input-v3 version 2, and otherwise enables text input again, the signal a version 1 compositor goes by, also right after the tap focused the field; `hide()` and `inputmode=\"none\"` send `hide_input_panel` with version 2. Focus leaving editable content disables text input, which puts the keyboard away; while the keyboard is up that waits 300 ms, so focus passing through a button keeps it. Composition with a physical keyboard's input method is never reset for a show. A seat with a touch screen and no keyboard works the same: the window counts as active while the compositor says it is.",
        "On Windows, tapping a text field with a finger or pen brings up the touch keyboard, and focus leaving editable content puts it away, as in Chrome. A mouse click or a script's `focus()` alone does not bring it up. A tap whose `touchend` is cancelled brings it up only when the tap moved the focus into the field, so focus and keyboard agree. A pen held down for longer than a finger's long press is not a tap. The fields are `<textarea>`, `<sk-editor>` and every `<input>` type typed into, unknown types included, not read-only or disabled.",
        "Windows decides whether the keyboard appears: by default not while a hardware keyboard is attached, following the user's touch keyboard setting. The host asks through the window's `InputPane` (`TryShow`, `TryHide`) and never steals focus. Show and hide calls are spaced 300 ms apart and the last one wins, as in Chrome; a hide waits that long, so a focus change that lands on a field again keeps the keyboard up.",
        'With `virtualkeyboardpolicy="manual"` on the field, a tap does not bring it up: `navigator.virtualKeyboard.show()` and `hide()` do, while that field has focus. With pop-out windows, each window acts on the call for its own focused field. `show()` works once the user has interacted with the page (`navigator.userActivation.hasBeenActive`), as in Chrome.',
        "While the keyboard covers the focused field, the field is scrolled into the part of its scroll containers above the keyboard.",
        "With `overlaysContent = true`, nothing is scrolled for you: `boundingRect` is the keyboard's rectangle in window CSS px, and `geometrychange` fires on `navigator.virtualKeyboard` when it changes. With `overlaysContent` false, `boundingRect` is all zeros and no `geometrychange` fires, as in Chrome.",
      ],
      limitations: [
        "Needs Windows 10 version 1803 or later, as in Chrome; on earlier versions the keyboard is not raised for you.",
        'Under Wayland, `boundingRect` stays all zeros and no `geometrychange` fires: no protocol tells an app where the on-screen keyboard is. With a version 1 compositor, `hide()` and `inputmode="none"` cannot put a keyboard away. Not tried with a compositor\'s keyboard yet.',
        "Only a keyboard docked at the bottom of the window is reported; a floating one covers nothing as far as the page is told, which is what Windows reports for it.",
        "The window does not shrink while the keyboard is up: a field nothing can scroll stays under it. Lay the page out from `boundingRect` with `overlaysContent` for that.",
        "`env(keyboard-inset-*)` is not supported.",
        "macOS has no touch keyboard: the object exists and does nothing.",
      ],
      related: ["inputmode", "touch-event"],
      aliases: [
        "navigator.virtualKeyboard",
        "VirtualKeyboard",
        "virtualkeyboardpolicy",
        "overlaysContent",
        "geometrychange",
        "touch keyboard",
        "on-screen keyboard",
        "soft keyboard",
      ],
    },
  ),
  prop("navigator.userAgentData", OK, "Structured information about the browser and platform.", {
    notes: ["`getHighEntropyValues` is supported."],
    aliases: ["NavigatorUAData", "getHighEntropyValues", "User-Agent Client Hints"],
  }),
  method("navigator.permissions.query", OK, "Reports the state of a permission.", {
    aliases: ["navigator.permissions", "Permissions API"],
  }),
  api("async-clipboard", "Async Clipboard", PART, "Reads and writes the system clipboard asynchronously.", {
    platforms: { windows: OK, macos: OK, linux: PART },
    limitations: [
      "Windows and macOS write and read `ClipboardItem`s (`text/plain`, `text/html`, `image/png`). On Linux every `write()` rejects with `NotAllowedError` and `read()` returns only `text/plain`, while `writeText` and `readText` work.",
    ],
    aliases: ["navigator.clipboard", "ClipboardItem", "clipboard.writeText", "clipboard.readText"],
  }),
  iface("PressureObserver", PART, "Observes changes in CPU pressure for the visible application window.", {
    since: "0.7.0",
    aliases: ["Compute Pressure API", "PressureRecord", "PressureObserver.knownSources"],
    notes: [
      'Construct with a callback, then call `observe("cpu", { sampleInterval })`. Records contain `source`, `state` and a monotonic `time` in milliseconds. `takeRecords()` drains queued records. `unobserve("cpu")` and `disconnect()` stop observation.',
    ],
    limitations: [
      "Observers run in the application window; a worker has no `PressureObserver`. Cross-origin permissions policies are outside this native window implementation.",
      "The only supported source is `cpu`. See [adaptive effects](/guides/adaptive-effects/) for the platform signals and examples.",
    ],
    related: ["navigator-get-battery"],
  }),
  method("navigator.getBattery", OK, "Reports the battery's charge level and charging state.", {
    aliases: ["BatteryManager", "Battery Status API"],
  }),
  prop("navigator.userActivation", OK, "Reports whether the user has interacted with the page.", {
    aliases: ["UserActivation", "user activation"],
  }),
  prop(
    "navigator.windowControlsOverlay",
    OK,
    "The area of the title bar that the window controls cover, for an app that draws its own title bar.",
    {
      aliases: ["WindowControlsOverlay", "titlebar-area"],
    },
  ),
  prop("launchQueue", OK, "Hands an installed app the files or URLs it was launched with.", {
    notes: ["Delivers the files and URLs the app was opened with."],
    aliases: ["LaunchParams", "window.launchQueue", "file handling"],
  }),
  method("getScreenDetails", OK, "Lists the displays and says which one holds the window (Window Management API).", {
    since: "0.11.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    limitations: [
      "Linux: `label` is empty, `isInternal` is `false`, and `devicePixelRatio` is the main window's for every display.",
    ],
    notes: [
      "See [window.getScreenDetails()](/window-api/get-screen-details/) for the coordinates and each platform's values.",
    ],
    aliases: ["ScreenDetails", "ScreenDetailed", "Window Management API", "multi-screen"],
  }),
  method("navigator.setAppBadge", OK, "Shows a badge on the app's icon.", {
    platforms: NOT_ON_LINUX,
    notes: [BADGE_NOTE],
    related: ["navigator-clear-app-badge"],
    aliases: ["setAppBadge", "Badging API"],
  }),
  method("navigator.clearAppBadge", OK, "Removes the badge from the app's icon.", {
    platforms: NOT_ON_LINUX,
    notes: [BADGE_NOTE],
    related: ["navigator-set-app-badge"],
    aliases: ["clearAppBadge", "Badging API"],
  }),
  prop("navigator.wakeLock", OK, "Keeps the screen from dimming or locking.", {
    notes: [
      "A `screen` request resolves once the system accepts it. On Linux it uses the desktop portal or, when Inhibit is unavailable or returns a nonzero response, Wayland idle inhibition on the app’s windows.",
      "The lock ends when the window is minimized or closed. For work that continues in the background, use [`power.keepAwake()`](/std/power/).",
    ],
    aliases: ["WakeLock", "wakeLock.request", "Screen Wake Lock"],
  }),
  method("navigator.share", OK, "Shares text, URLs or files through the system's share mechanism.", {
    platforms: NOT_ON_LINUX,
    notes: [SHARE_NOTE],
    related: ["navigator-can-share"],
    aliases: ["Web Share"],
  }),
  method("navigator.canShare", OK, "Reports whether some data can be shared with `navigator.share`.", {
    platforms: NOT_ON_LINUX,
    notes: [SHARE_NOTE],
    related: ["navigator-share"],
    aliases: ["Web Share"],
  }),
  api("passkeys", "Passkeys", OK, "Signs in with public-key credentials instead of passwords.", {
    platforms: NOT_ON_LINUX,
    notes: [
      "Windows Hello, iCloud Keychain, security keys, phones.",
      "With the relying party named by the app, the client data's `origin` is `https://<rpId>`, which is what the relying party's server should expect.",
      "A page served over https from the relying party's domain keeps its own origin and needs neither `rp.id` nor `rpId`.",
    ],
    limitations: [
      "No conditional mediation (autofill).",
      "Needs Windows 10 version 1903 or later. On an earlier one `create()` and `get()` reject with `NotSupportedError` and `isUserVerifyingPlatformAuthenticatorAvailable()` resolves `false`.",
      "A web page's relying party ID defaults to its own domain. An app has no web origin, so it names the relying party itself: `rp.id` in `create()`, `rpId` in `get()`.",
      "On macOS the system serves a relying party only to an app associated with its domain: the app must be signed with a provisioning profile that grants the Associated Domains entitlement `webcredentials:<rpId>`, and `https://<rpId>/.well-known/apple-app-site-association` must list the app under `webcredentials`.",
      "On macOS, without that association, `create()` and `get()` reject with `NotAllowedError` and `isUserVerifyingPlatformAuthenticatorAvailable()` resolves `false`.",
      "On macOS the client data is the system's own, with the origin `https://<rpId>`.",
    ],
    aliases: [
      "navigator.credentials",
      "PublicKeyCredential",
      "WebAuthn",
      "credentials.create",
      "credentials.get",
      "rpId",
    ],
  }),
  iface("Notification", GONE, "Shows a system notification.", {
    aliases: ["Notifications API", "Notification.requestPermission"],
  }),
  api(
    "gamepad",
    "Gamepad",
    PART,
    "Reads controller buttons and axes, reports connections and plays supported rumble effects.",
    {
      since: "0.10.0",
      aliases: ["navigator.getGamepads", "getGamepads", "Gamepad API"],
    },
  ),
  api("geolocation", "Geolocation", NO, "Reports the device's location.", {
    aliases: ["navigator.geolocation", "getCurrentPosition", "watchPosition"],
  }),
  api("vibration", "Vibration", NO, "Vibrates the device.", {
    related: deviceRelated("vibration"),
    aliases: ["navigator.vibrate"],
  }),
  api("web-bluetooth", "Web Bluetooth", NO, "Connects to Bluetooth Low Energy devices.", {
    related: deviceRelated("web-bluetooth"),
    aliases: ["navigator.bluetooth"],
  }),
  api("webusb", "WebUSB", NO, "Connects to USB devices.", {
    related: deviceRelated("webusb"),
    aliases: ["navigator.usb"],
  }),
  api("webhid", "WebHID", NO, "Connects to human interface devices such as keyboards and game controllers.", {
    related: deviceRelated("webhid"),
    aliases: ["navigator.hid"],
  }),
  api("web-serial", "Web Serial", NO, "Connects to serial ports.", {
    related: deviceRelated("web-serial"),
    aliases: ["navigator.serial"],
  }),
]);

export const entries: readonly WebEntry[] = [
  ...languageAndScheduling,
  ...domAndEvents,
  ...networking,
  ...streams,
  ...storage,
  ...graphics,
  ...systemIntegration,
];

export const entriesBySlug: ReadonlyMap<string, WebEntry> = new Map(entries.map((e) => [e.slug, e]));
