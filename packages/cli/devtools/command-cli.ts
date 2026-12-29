import { resolve } from "node:path";

export type Flags = Record<string, string | boolean>;

export class UsageError extends Error {}

// The explicit annotation is load-bearing: TypeScript narrows after a `never`-returning call only
// for a function declaration or a const with a declared type.
const die: (message: string) => never = (message) => {
  throw new UsageError(message);
};

export const num = (v: unknown): number | undefined => {
  if (v === undefined || v === "") return undefined;
  const n = Number(v);
  return Number.isFinite(n) ? n : undefined;
};

/** A flag's number: without one it is a mistake, not the default. */
const numberFlag = (value: unknown, name: string): number | undefined => {
  if (value === undefined) return undefined;
  return (typeof value === "boolean" ? undefined : num(value)) ?? die(`${name} needs a number`);
};

const compact = (o: Record<string, unknown>): Record<string, unknown> => {
  for (const k of Object.keys(o)) if (o[k] === undefined) delete o[k];
  return o;
};

const integerFlag = (
  value: unknown,
  name: string,
  minimum = 0,
  maximum = Number.MAX_SAFE_INTEGER,
): number | undefined => {
  if (value === undefined) return undefined;
  if (value === true || value === false || value === "") die(`${name} needs an integer`);
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < minimum || parsed > maximum)
    die(`${name} must be an integer between ${minimum} and ${maximum}`);
  return parsed;
};
const stringFlag = (value: unknown): string | undefined => (typeof value === "string" ? value : undefined);

export interface ArgSpec {
  type: "string" | "number" | "boolean" | "array";
  items?: { type: "string" };
  description: string;
  required?: boolean;
}

export const WINDOW_ARG = {
  type: "number",
  description:
    "which of the target's OS windows the command is about (sk_windows lists them; " +
    "default: the primary one). One process can paint several windows off one retained " +
    "tree, and they are in different client spaces",
} satisfies ArgSpec;

export interface CommandSpec {
  cmd: string;
  /** Other CLI spellings of the verb; the request still carries `cmd`. */
  aliases?: string[];
  description: string;
  usage: string[];
  args: Record<string, ArgSpec>;
  cli: (rest: string[], flags: Flags) => Record<string, unknown>;
  /** What an MCP client sends unless it says otherwise. */
  mcp?: Record<string, unknown>;
}

const withIndex = (o: Record<string, unknown>, flags: Flags): Record<string, unknown> => {
  const index = num(flags.index);
  return index === undefined ? o : { ...o, index };
};

const selectorOrNode = (cmd: string, rest: string[], flags: Flags): Record<string, unknown> => {
  const node = num(flags.node);
  if (!rest[0] && node === undefined) die(`${cmd} needs a selector or --node <id>`);
  return compact({ selector: rest[0] || undefined, node });
};

type Cli = Pick<CommandSpec, "description" | "usage" | "cli" | "aliases" | "mcp">;

/** `<url or module>:<line>[:<column>]`, or a bare line, beside --script, --line and --column. */
const place = (at: string | undefined, flags: Flags): Record<string, unknown> => {
  const [, url, line, column] = at?.match(/^(?:(.+?):)?(\d+)(?::(\d+))?$/) ?? [undefined, at];
  return {
    url: url || undefined,
    script: integerFlag(flags.script, "--script"),
    line: num(line) ?? integerFlag(flags.line, "--line", 1),
    column: num(column) ?? integerFlag(flags.column, "--column", 1),
    generated: flags.generated === true ? true : undefined,
  };
};

const debugArgs = (rest: string[], flags: Flags): Record<string, unknown> => {
  const [op = "status", first, second] = rest;
  const needed = (value: string | undefined, what: string): string => value ?? die(`debug ${op} needs ${what}`);
  const located = () => {
    const at = place(first, flags);
    return at.line === undefined ? die(`debug ${op} needs a place: <url or module>:<line>[:<column>]`) : at;
  };
  const limit = integerFlag(flags.limit, "--limit", 1);
  const frame = integerFlag(flags.frame, "--frame");
  switch (op) {
    case "status":
    case "list":
      return { op: "status" };
    case "enable":
      return { op, statements: flags["no-statements"] === true ? false : undefined };
    case "break":
      if (flags.on !== undefined)
        return { op, ...selectorOrNode("debug break", rest.slice(1), flags), on: stringFlag(flags.on) };
      return { op, ...located(), condition: stringFlag(flags.if), log: stringFlag(flags.log) };
    case "unbreak":
      return { op, breakpoint: integerFlag(first, "the breakpoint", 1) };
    case "exceptions":
      return { op, mode: needed(first, "none, uncaught or all") };
    case "step":
      if (first !== "to") return { op, kind: first ?? "over" };
      return { op, kind: "to", ...place(needed(second, "a place: [<url or module>:]<line>[:<column>]"), flags) };
    case "stack":
      return { op, limit, offset: integerFlag(flags.offset, "--offset") };
    case "frame":
      return { op: "select", frame: integerFlag(needed(first, "a number from `debug stack`"), "the frame") };
    case "scopes":
      return { op, frame, limit, scope: integerFlag(flags.scope, "--scope") };
    case "props":
      return { op: "properties", object: needed(first, "the number of an object, such as 3.17"), limit };
    case "eval":
      return { op, expression: needed(first, "code"), frame };
    case "set":
      return {
        op,
        name: needed(first, "a variable and an expression"),
        expression: needed(second, "an expression"),
        frame,
        scope: integerFlag(flags.scope, "--scope"),
      };
    case "source": {
      return { op, ...place(first, flags), limit: limit ?? 40 };
    }
    case "symbols":
      return { op, folder: resolve(needed(first, "the .sk/symbols folder of the app's build")) };
    case "detach":
    case "pause":
    case "resume":
    case "scripts":
    case "stop":
    case "wait":
      return { op };
    default:
      return die(`debug has no \`${op}\``);
  }
};

export const cli = {
  ping: {
    description: "Is a host alive on this dist slot? Returns {pid, root}.",
    usage: ["  ping                                is a host alive on this dist slot?"],
    cli: () => ({}),
  },
  query: {
    description:
      "querySelectorAll through the REAL cascade matcher. Returns [{id, tag, classes, text, " +
      "bounds, scopes}]. An unsupported selector (`:has()`, `::before`, `:visited`, ...) is an " +
      "error carrying the same advisory the stylesheet compiler prints.",
    usage: ["  query    <selector>                 match through the real sk-css cascade matcher"],
    cli: (rest) => {
      if (!rest[0]) die("query needs a selector");
      return { selector: rest[0] };
    },
  },
  text: {
    description: "textContent of the matched subtree (or a native <input>'s live buffer).",
    usage: ["  text     <selector> [--index N]     textContent of the subtree (or an <input>'s buffer)"],
    cli: (rest, flags) => {
      if (!rest[0]) die("text needs a selector");
      return withIndex({ selector: rest[0] }, flags);
    },
  },
  tree: {
    description:
      "Dump the retained tree (kind / tag / classes / props / scopes / listeners / text / " +
      "bounds / children). `kind` is element | text | anchor — a text node and a Vue fragment " +
      "anchor both have an EMPTY tag, so label a row by kind, never by tag.",
    usage: ["  tree     [selector] [--depth N] [--node ID]   dump the retained tree"],
    cli: (rest, flags) => compact({ selector: rest[0] || undefined, node: num(flags.node), depth: num(flags.depth) }),
  },
  styles: {
    description:
      "The node's folded ComputedStates: base + the hover/active/focus/focus-visible rungs, " +
      "transitions and extras, plus `live` (the style in EFFECT this frame). Takes a node id " +
      "instead of a selector when you already have one.",
    usage: ["  styles   <selector|--node ID> [--index N]     the node's folded ComputedStates"],
    cli: (rest, flags) => withIndex(selectorOrNode("styles", rest, flags), flags),
  },
  rules: {
    description:
      "WHICH rules produced this node's styles, in cascade order ((specificity, order) ascending, " +
      "so the last declaration of a property wins). Each rule carries its selector, @media " +
      "prelude, state bucket (base/hover/active/focus/...), pseudo-element, declarations as the " +
      "author wrote them, and the sk-css advisories about THAT rule — i.e. which of its " +
      "declarations this engine does not implement.",
    usage: [
      "  rules    <selector|--node ID> [--index N]     the RULES that matched it, in",
      "                                     cascade order — selector, @media, source",
      "                                     order, declarations, per-rule advisories",
    ],
    cli: (rest, flags) => withIndex(selectorOrNode("rules", rest, flags), flags),
  },
  highlight: {
    description:
      "Draw the inspector's outline over a node in the app (a blue box plus a `tag.class · WxH` " +
      "chip), or clear it. Painted by the host shell, so it never appears in the app's own tree " +
      "and never takes a click. Pass ttlMs to make it expire by itself; `window` decides which " +
      "window paints it.",
    usage: [
      "  highlight <selector|--node ID> [--index N] [--ttl MS] [--label TEXT]",
      "  highlight --clear                  the inspector outline, drawn over the app",
    ],
    cli: (rest, flags) => {
      const node = num(flags.node);
      if (flags.clear || (!rest[0] && node === undefined)) return { clear: true };
      return withIndex(
        compact({
          selector: rest[0] || undefined,
          node,
          ttlMs: num(flags.ttl),
          label: typeof flags.label === "string" && flags.label ? flags.label : undefined,
        }),
        flags,
      );
    },
  },
  pick: {
    aliases: ["picker"],
    description:
      "Without op, poll the node under the real pointer: {x,y,insideWindow,window,path,node}. " +
      "With op=start, arm the native element picker; the next target click is consumed before " +
      "application handlers and selects a node. op=status renews its 15-second lease and returns " +
      "active/selected/cancelled, generation and selection. Escape or op=stop cancels.",
    usage: ["  pick     [start|status|stop]         poll, or control the native click picker"],
    cli: (rest, flags) => {
      const op = rest[0] ?? stringFlag(flags.op);
      if (op !== undefined && !["start", "status", "stop"].includes(op)) die("pick op must be start, status or stop");
      return compact({ op });
    },
  },
  click: {
    description:
      "Scroll the selected element into view and synthesize mousedown, mouseup and click " +
      "with pointer focus. Hidden, zero-size and covered targets fail. Use sk_mouse for hover " +
      "and active styles. Errors on 0 or >1 matches unless `index` is given.",
    usage: ["  click    <selector> [--index N] [--button N]"],
    cli: (rest, flags) => {
      if (!rest[0]) die("click needs a selector");
      return withIndex(compact({ selector: rest[0], button: num(flags.button) }), flags);
    },
  },
  focus: {
    description:
      "el.focus(). The focus/blur events come from gpui's focus observers, so it reports " +
      "identically to a click or a Tab.",
    usage: ["  focus    <selector> [--index N]"],
    cli: (rest, flags) => {
      if (!rest[0]) die("focus needs a selector");
      return withIndex({ selector: rest[0] }, flags);
    },
  },
  type: {
    description:
      "Focus the node and type `text` one keystroke at a time through gpui's real key path, so " +
      "keydown / input / v-model all fire exactly as they do for a physical key — including the " +
      "app's own preventDefault() guards.",
    usage: ["  type     <selector> <text> [--index N]"],
    cli: (rest, flags) => {
      if (rest.length < 2) die('type needs a selector and text: ctl type ".field" "hello"');
      return withIndex({ selector: rest[0], text: rest.slice(1).join(" ") }, flags);
    },
  },
  ime: {
    description:
      "Stand in for the IME on a text field: `text` becomes the composition's pre-edit, or with " +
      '`commit` its committed text ("" cancels it). compositionstart, beforeinput, ' +
      "compositionupdate, input and compositionend fire in Chromium's order, from the widget's " +
      "own path. For testing where no IME is installed; no keystroke is sent.",
    usage: ["  ime      <selector> <text> [--commit] [--index N]"],
    cli: (rest, flags) => {
      if (!rest[0]) die('ime needs a selector and text: ctl ime ".field" "か" [--commit]');
      return withIndex(
        compact({ selector: rest[0], text: rest.slice(1).join(" "), commit: flags.commit === true || undefined }),
        flags,
      );
    },
  },
  key: {
    description:
      "Send one keystroke: `Enter`, `Escape`, `Shift+Tab`, `Ctrl+A`, `ArrowDown`, ... With a " +
      "selector the node is focused first; without one it goes to whatever already has focus.",
    usage: ["  key      <Key|Mod+Key> [selector] [--index N] [--code KeyW] [--action press|down|up] [--repeat]"],
    cli: (rest, flags) => {
      if (!rest[0]) die("key needs a key name: ctl key Enter [selector]");
      return withIndex(
        compact({
          key: rest[0],
          selector: rest[1] || undefined,
          code: stringFlag(flags.code),
          action: stringFlag(flags.action),
          repeat: flags.repeat === true || undefined,
        }),
        flags,
      );
    },
  },
  "drag-files": {
    description: "Simulate an OS drag at a selector or client coordinates. Returns the negotiated dropEffect.",
    usage: ["  drag-files [enter|over|leave|drop] --paths <path> ... --at <x,y> [--ctrl|--shift|--alt|--meta]"],
    cli: (rest, flags) => {
      const parts = [...rest];
      const kind = parts.length && ["drop", "enter", "over", "leave"].includes(parts[0]!) ? parts.shift() : undefined;
      const first = stringFlag(flags.paths);
      if (parts.length && !first) die("drag-files expects --paths before file names");
      const at = stringFlag(flags.at)?.split(",");
      if (at && (at.length !== 2 || at.some((v) => v.trim() === "" || !Number.isFinite(Number(v)))))
        die("--at needs x,y");
      return compact({
        kind: kind ?? stringFlag(flags.kind),
        paths: first ? [first, ...parts] : undefined,
        selector: stringFlag(flags.selector),
        x: at ? Number(at[0]) : num(flags.x),
        y: at ? Number(at[1]) : num(flags.y),
        index: num(flags.index),
        allowed: integerFlag(flags.allowed, "allowed", 0, 7),
        text: stringFlag(flags.text),
        url: stringFlag(flags.url),
        ctrl: flags.ctrl || undefined,
        shift: flags.shift || undefined,
        alt: flags.alt || undefined,
        meta: flags.meta || undefined,
      });
    },
  },
  "drag-document": {
    description: "Drive a document drag between windows with synthetic mouse input.",
    usage: ["  drag-document arm|cancel", "  drag-document enter|over|leave|drop <selector>"],
    cli: (rest, flags) => {
      const kind = rest[0];
      if (!kind || !["arm", "enter", "over", "leave", "drop", "cancel"].includes(kind))
        die("drag-document needs a valid stage");
      return compact({ kind, selector: rest[1], window: num(flags.window) });
    },
  },
  mouse: {
    description:
      "Dispatch a pointer event through the window hit test. A selector scrolls each enclosing " +
      "scroller to reveal the target and aims at its visible centre. Coordinates never scroll. " +
      "Reports which node holds focus afterwards. No cursor moves and no window is activated.",
    usage: [
      "  mouse    [selector] [--x N --y N] [--kind move|down|up|click] [--button N]",
      "           [--held] [--clicks N] [--shift]",
      "                                     a REAL pointer event through gpui's hit",
      "                                     test (hover, z-order, pointer-events all",
      "                                     apply); reports which node has focus after",
    ],
    cli: (rest, flags) => {
      // Unlike `click`, this is decided by the hit test, so it proves an element is reachable and exercises `:hover`.
      const base = compact({
        kind: flags.kind ? String(flags.kind) : "move",
        button: num(flags.button),
        held: flags.held ? true : undefined,
        clicks: num(flags.clicks),
        shift: flags.shift ? true : undefined,
      });
      if (rest[0]) return withIndex({ ...base, selector: rest[0] }, flags);
      const x = num(flags.x);
      const y = num(flags.y);
      if (x === undefined || y === undefined) die("mouse needs a selector, or both --x and --y");
      return { ...base, x, y };
    },
  },
  pen: {
    description:
      "A stylus event at a window coordinate, dispatched the way a platform reports a pen: the page gets " +
      '`pointerType: "pen"` pointer events with pressure and tilt, then the mouse events. A move with ' +
      "--from-x/--from-y and --steps N carries N readings --interval ms apart (default 4), its " +
      "getCoalescedEvents(), and feeds its getPredictedEvents(). No OS input.",
    usage: [
      "  pen      [selector] [--x N --y N] [--kind hover|down|move|up|leave] [--pressure P]",
      "           [--tilt-x D] [--tilt-y D] [--twist D] [--eraser] [--barrel]",
      "           [--from-x N --from-y N --from-pressure P --steps N --interval MS]",
      "                                     a pen event through gpui's dispatch",
    ],
    cli: (rest, flags) => {
      const base = compact({
        kind: flags.kind ? String(flags.kind) : "hover",
        pressure: num(flags.pressure),
        tiltX: num(flags["tilt-x"]),
        tiltY: num(flags["tilt-y"]),
        twist: num(flags.twist),
        eraser: flags.eraser ? true : undefined,
        barrel: flags.barrel ? true : undefined,
        fromX: num(flags["from-x"]),
        fromY: num(flags["from-y"]),
        fromPressure: num(flags["from-pressure"]),
        steps: num(flags.steps),
        interval: num(flags.interval),
      });
      if (rest[0]) return withIndex({ ...base, selector: rest[0] }, flags);
      const x = num(flags.x);
      const y = num(flags.y);
      if (x === undefined || y === undefined) die("pen needs a selector, or both --x and --y");
      return { ...base, x, y };
    },
  },
  touch: {
    description:
      "A touch contact at a window coordinate, dispatched the way a platform reports a finger: the page gets " +
      '`pointerType: "touch"` pointer events, each --id its own pointer, captured to where it went down; the first ' +
      "contact of a sequence is primary and also gets the mouse events and `click`. Pressure and contact size only " +
      "when given, as a digitizer that reports them. No OS input.",
    usage: [
      "  touch    [selector] [--x N --y N] [--kind start|move|end|cancel] [--id N]",
      "           [--pressure P] [--width N --height N] [--time MS]",
      "                                     a touch contact through gpui's dispatch",
    ],
    cli: (rest, flags) => {
      const base = compact({
        kind: flags.kind ? String(flags.kind) : "move",
        id: num(flags.id),
        pressure: num(flags.pressure),
        width: num(flags.width),
        height: num(flags.height),
        time: num(flags.time),
      });
      if (rest[0]) return withIndex({ ...base, selector: rest[0] }, flags);
      const x = num(flags.x);
      const y = num(flags.y);
      if (x === undefined || y === undefined) die("touch needs a selector, or both --x and --y");
      return { ...base, x, y };
    },
  },
  scroll: {
    description:
      "Scroll a container by (dx, dy) CSS pixels through its own gpui ScrollHandle and fire the " +
      "`scroll` event. The node must have `overflow: scroll|auto` in the cascade. This proves a " +
      "container CAN scroll and says nothing about the gesture — sk_wheel is the gesture.",
    usage: ["  scroll   <selector> <dy> [--dx N] [--index N]"],
    cli: (rest, flags) => {
      if (!rest[0]) die("scroll needs a selector");
      return withIndex({ selector: rest[0], dx: num(flags.dx) ?? 0, dy: num(rest[1]) ?? num(flags.dy) ?? 0 }, flags);
    },
  },
  wheel: {
    description:
      "A REAL wheel event at a window coordinate, through gpui's own hit test — what an app's own " +
      "@wheel handler sees. THE DELTAS ARE THE DOM'S: dy > 0 scrolls DOWN, as WheelEvent.deltaY " +
      "means (gpui carries the platform's opposite sign; the conversion is one place on each " +
      "side). Aim it with a selector or with x + y.",
    usage: [
      "  wheel    [selector] [--x N --y N] --dy N [--dx N] [--lines] [--ctrl] [--shift] [--alt]",
      "           [--phase start|move|end|cancel]",
      "                                     a REAL wheel event through gpui's hit",
      "                                     test — what an app's own @wheel handler",
      "                                     sees. DOM signs: --dy 200 scrolls DOWN.",
      "                                     (`scroll` drives a container's handle",
      "                                     directly and never involves the wheel)",
    ],
    cli: (rest, flags) => {
      const dy = num(flags.dy) ?? 0;
      const dx = num(flags.dx) ?? 0;
      const phase = stringFlag(flags.phase);
      if (!dy && !dx && (phase ?? "move") === "move")
        die("wheel needs --dy (or --dx); DOM signs, so --dy 200 scrolls down");
      const keys = {
        ...(flags.ctrl ? { ctrl: true } : {}),
        ...(flags.shift ? { shift: true } : {}),
        ...(flags.alt ? { alt: true } : {}),
        ...(flags.lines ? { lines: true } : {}),
        ...(phase ? { phase } : {}),
      };
      if (rest[0]) return withIndex({ selector: rest[0], dx, dy, ...keys }, flags);
      const x = num(flags.x);
      const y = num(flags.y);
      if (x === undefined || y === undefined) die("wheel needs a selector, or both --x and --y");
      return { dx, dy, x, y, ...keys };
    },
  },
  pinch: {
    description:
      "Send a trackpad magnification through the native window's hit test. Scale is relative to the preceding update.",
    usage: ["  pinch [start|change|end|cancel] [selector] --scale 1.5 [--at x,y] [--mods alt,shift]"],
    cli: (rest, flags) => {
      const parts = [...rest];
      const kind =
        parts[0] && ["start", "change", "end", "cancel", "gesture"].includes(parts[0]) ? parts.shift() : "gesture";
      const selector = parts.shift() ?? stringFlag(flags.selector);
      const at = stringFlag(flags.at)?.split(",");
      if (at && (at.length !== 2 || at.some((v) => !v.trim() || !Number.isFinite(Number(v))))) die("--at needs x,y");
      const x = at ? Number(at[0]) : num(flags.x);
      const y = at ? Number(at[1]) : num(flags.y);
      if (parts.length || (!selector && (x === undefined || y === undefined)))
        die("pinch needs a selector or --at x,y");
      const scale = num(flags.scale);
      if (scale === undefined ? kind === "gesture" || kind === "change" : !Number.isFinite(scale) || scale <= 0)
        die("pinch needs a positive --scale for each change");
      const mods = stringFlag(flags.mods)?.split(",") ?? [];
      if (mods.some((m) => !["ctrl", "shift", "alt", "meta"].includes(m))) die("--mods takes ctrl, shift, alt or meta");
      return compact({
        kind,
        selector,
        x,
        y,
        index: num(flags.index),
        scale,
        ctrl: flags.ctrl || mods.includes("ctrl") || undefined,
        shift: flags.shift || mods.includes("shift") || undefined,
        alt: flags.alt || mods.includes("alt") || undefined,
        meta: flags.meta || mods.includes("meta") || undefined,
      });
    },
  },
  "style-set": {
    description: "Override an inline style until reload. An empty value removes it.",
    usage: ["  style-set <property> <value> --node ID"],
    cli: (rest, flags) => {
      const node = num(flags.node);
      if (node === undefined || !rest[0] || rest.length < 2) die("style-set needs --node, a property and a value");
      return { node, property: rest[0], value: rest.slice(1).join(" ") };
    },
  },
  "style-toggle": {
    description: "Toggle one declaration of a matched rule for this node.",
    usage: ["  style-toggle --node ID --rule ORDER --index N"],
    cli: (_, flags) => {
      const node = num(flags.node),
        rule = num(flags.rule),
        index = num(flags.index);
      if (node === undefined || rule === undefined || index === undefined)
        die("style-toggle needs --node, --rule and --index");
      return { node, rule, index };
    },
  },
  complete: {
    description: "Complete console input at a UTF-16 offset, with the selected node as $0.",
    usage: ["  complete <text> [--cursor N] [--node ID]"],
    cli: (rest, flags) => {
      const text = rest.join(" ");
      return compact({ text, cursor: num(flags.cursor) ?? text.length, node: num(flags.node) });
    },
  },
  eval: {
    description:
      "Evaluate JavaScript inside the app's JSC, in global scope. Returns {value, type} or " +
      "{exception, stack}. The escape hatch for everything the other tools do not cover.",
    usage: ["  eval     <js source> [--await] [--node ID] [--source worker:1]"],
    cli: (rest, flags) => {
      if (!rest.length) die("eval needs a JS source string");
      return compact({
        js: rest.join(" "),
        await: flags.await ? true : undefined,
        node: num(flags.node),
        source: stringFlag(flags.source),
      });
    },
  },
  debug: {
    description:
      "Debug the app's JavaScript: breakpoints with conditions and logpoints, pauses on exceptions, " +
      "stepping, the stack, scopes, and code run in a frame. op=break sets a breakpoint at a line of " +
      "a source file (op=source shows it as the app loaded it); then make the app run it, op=wait for the " +
      "pause, look at op=stack and op=scopes, and op=step or op=resume. A breakpoint follows its line " +
      "through hot updates. op=break with a `selector` or `node` and `on` stops before script changes " +
      "that element. Workers and isolates pause by themselves while the window goes on: pass the " +
      "`context` that op=wait names to the other ops. While the window is paused, sk_eval runs " +
      "in the selected frame, sk_ping, sk_logs, sk_net, sk_issues, sk_sources and sk_perf answer, and " +
      "everything else says that it is paused. Always end with op=detach: an attached debugger slows " +
      "the app down. Object numbers and frames are valid during their pause only.",
    usage: [
      "  debug                               whether the app is paused, and the breakpoints",
      "  debug break src/App.vue:12[:5] [--if EXPR] [--log EXPR]   stop there, or print there",
      "  debug break <selector|--node ID> --on children|attributes|removal",
      "                                      stop before script changes that element",
      "  debug unbreak [N]                   remove a breakpoint, or all of them",
      "  debug exceptions none|uncaught|all  stop where one is thrown",
      "  debug pause                         stop at the next statement that runs",
      "  debug wait [--timeout MS]           until the app pauses (default 60000)",
      "  debug resume                        go on",
      "  debug step [over|into|out]          a statement further, into a call, out of the function",
      "  debug step to [src/App.vue:]20      run to a line",
      "  debug stack                         the frames; `debug frame N` selects one",
      "  debug scopes [--frame N]            the variables of the selected frame",
      "  debug props 3.17                    the properties of an object, by its number",
      '  debug eval "a + b" [--frame N]      run code in the frame',
      '  debug set name "EXPR"               give a variable another value',
      "  debug stop                          end an evaluation that hangs",
      "  debug scripts                       what the app has loaded",
      "  debug source [src/App.vue[:LINE]] [--limit N]   a file as the app loaded it",
      "                                      --generated here, with break and step to: the code",
      "                                      the app runs, after the compiler",
      "  debug symbols dist/release/.sk/symbols   the source map of a packaged app that was copied",
      "                                      away from its build; beside it, the app finds it itself",
      "  debug enable [--no-statements]      attach, for `debugger` statements",
      "  debug detach                        end the session: its breakpoints go, the app resumes",
      "                                      it also ends five minutes after its last debug command;",
      "                                      --session NAME keeps several apart",
      "                                      --context worker:1 with any of them: in a worker or an",
      "                                      isolate, which pause by themselves; `debug` lists them",
    ],
    mcp: { session: "mcp" },
    cli: (rest, flags) =>
      compact({
        session: stringFlag(flags.session) || "ctl",
        context: stringFlag(flags.context),
        ...debugArgs(rest, flags),
      }),
  },
  logs: {
    description:
      "The host's log ring (500 entries): console output, [js uncaught] errors, CSS diagnostics " +
      "and compat advisories, plus `next` (the cursor) and the current status line. An entry may " +
      "carry `styles` (where each `%c` run began and what it declared), `table` (the rows of " +
      "`console.table`), `group` and `depth` (console groups) and `stack` (where a warning, an error " +
      "or a trace was logged; `stack` maps it to source files). Page with `since`.",
    usage: ["  logs     [--since N]"],
    cli: (_rest, flags) => compact({ since: num(flags.since) }),
  },
  stack: {
    description:
      "Map the frames of a JS stack to the source files of a dev build. Each frame has its `function`, " +
      "`url`, `line` and `column`, and `original` ({file, line, column}) when a source map covers it; " +
      "`internal` marks frames of the runtime and the engine.",
    usage: ["  stack    <text>                    text as in Error.stack, one frame per line"],
    cli: (rest) => {
      if (!rest.length) die("stack needs the text of an Error.stack");
      return { text: rest.join(" ") };
    },
  },
  screenshot: {
    description:
      "Capture the app window (or the one `window` names) to a PNG. Default backend is gpui's render_to_image readback: the " +
      "CLIENT area exactly (clientX/clientY come back 0), works unfocused, occluded, off-screen " +
      "and minimized, and never raises or activates the window — but it cannot see a mica/acrylic " +
      "backdrop, which DWM composites under the app. Pass backend=print_window for the composed " +
      "image (PrintWindow(PW_RENDERFULLCONTENT), whole window rect, stale when minimized).",
    usage: ["  screenshot [path] [--backend auto|render_to_image|print_window]"],
    cli: (rest, flags) =>
      compact({
        // A relative path on a CLI means relative to where it was typed; the host's cwd is its own.
        path: rest[0] ? resolve(rest[0]) : undefined,
        backend: flags.backend ? String(flags.backend) : undefined,
      }),
  },
  windows: {
    description:
      "Every OS window this process paints — {id, kind (main|popout), title, root, viewport, " +
      "scale, focused, hovered} — plus `inspectors`, the inspector opened with F12 " +
      "if present. One process can paint several windows off one retained tree, so this is " +
      "where the `window` argument's values come from.",
    usage: [
      "  windows                            the app windows and any open inspector",
      "  windows --native                   include platform window diagnostics",
    ],
    cli: (_rest, flags) => compact({ native: flags.native ? true : undefined }),
  },
  perf: {
    description:
      "The rolling frame window, always on: {frames, uptimeMs, bootMs, avgMs, p50Ms, p95Ms, " +
      "maxMs, fps, budgetMs, samples[], nodes, windows, phases}. `budgetMs` is the display's " +
      "refresh interval (null when unreported). One Instant read and one store per frame, " +
      'so "why is this janky" can be asked of a host that is already running. `phases` reports ' +
      "whether SK_PERF's stderr breakdown is on rather than duplicating its counters (reading " +
      "them would clear them under the person profiling).",
    usage: [
      "  perf                               the rolling frame window: fps, p50/p95,",
      "                                     node count, boot->first-frame",
    ],
    cli: () => ({}),
  },
  mem: {
    description:
      "Where the process's memory is, computed on demand. `breakdown` (BYTES) has categories that " +
      "SUM to the committed address space — loaded images (exe + DLLs), mapped files, JSC " +
      "(mimalloc + JIT), the Rust heap (the process heap, split by subsystem when counted), and " +
      "'other private' (driver heaps, stacks: what no allocator accounts for) — plus GPU memory " +
      "beside them. The other sections (MB; `…Bytes` fields are bytes): OS counters, the " +
      "address-space walk, heap summaries, the Rust heap count (on by default in a dev build, " +
      "SK_MEMSTATS=0/1 overrides), JSC's GC heap and mimalloc, GPU per adapter LUID, gpui's sprite " +
      "atlas and decoded-image cache, the painted-image registry, the retained tree per node, the " +
      "devtools' own rings. `gc` first runs two full synchronous JSC collections and returns free " +
      "pages to the OS (it changes state) and reports what that freed; `code` does the same after deleting " +
      "all compiled code that is not running (it recompiles on demand), which tells code from data.",
    usage: [
      "  mem      [--gc] [--code] [--regions]  where the process's memory is (--gc: a full JSC",
      "                                     collection first, before/after reported;",
      "                                     --code: also delete compiled code first;",
      "                                     --regions: walk the heap too, list the biggest",
      "                                     unattributed reservations)",
    ],
    cli: (_rest, flags) =>
      compact({
        gc: flags.gc ? true : undefined,
        code: flags.code ? true : undefined,
        regions: flags.regions ? true : undefined,
      }),
  },
  trace: {
    description:
      "Record instrumented main-thread elapsed time. recording-start/recording-stop/recording-status " +
      "control bounded ordered captures; frames pages summaries and frame pages nested calls with " +
      "parentId, selfMs, durationMs, counters, callsites and hints. These are CPU/host timings, " +
      "not GPU timestamps or sampled CPU cycles. Legacy start/stop/peek/mark retain their aggregate " +
      "phase report (and still refuse SK_PERF counter ownership conflicts).",
    usage: [
      "  trace    recording-start [--cap N] | recording-stop | recording-status",
      "  trace    frames [--offset N] [--limit N]",
      "  trace    frame --frame-id ID [--offset N] [--limit N]",
      "  trace    start [--cap N] | stop [--frames] | peek [--frames] | mark <label>",
    ],
    cli: (rest, flags) => {
      const op = rest[0] || stringFlag(flags.op) || "peek";
      if (["recording-start", "recording-stop", "recording-status", "frames", "frame"].includes(op)) {
        const frameId = integerFlag(
          flags["frame-id"] ?? flags.frameId ?? (op === "frame" ? rest[1] : undefined),
          "--frame-id",
        );
        if (op === "frame" && frameId === undefined) die("trace frame needs --frame-id ID");
        return compact({
          op,
          frameId,
          offset: integerFlag(flags.offset, "--offset"),
          limit: integerFlag(flags.limit, "--limit", 1, op === "frames" ? 240 : 1000),
          cap: integerFlag(flags.cap, "--cap", 16, 10000),
        });
      }
      if (!["start", "stop", "peek", "mark"].includes(op)) die("unknown trace op");
      if (op === "mark" && !rest[1] && typeof flags.label !== "string") die("trace mark needs a label");
      return compact({
        op,
        frames: flags.frames ? true : undefined,
        label: op === "mark" ? (typeof flags.label === "string" ? flags.label : rest.slice(1).join(" ")) : undefined,
        cap: num(flags.cap),
      });
    },
  },
  net: {
    description:
      "Every fetch(), XMLHttpRequest and WebSocket the app opened, from BOOT — a bounded ring of " +
      "300 summary rows. `kind` is fetch, xhr or ws; a socket's `phase` is open-requested / open / " +
      "error / close and its messages are COUNTED rather than logged. The ring outlives " +
      "location.reload() and a dev host's cold restart: the host puts a `kind: reload` marker row " +
      "(`cause` says which) between " +
      "the runs, and the rows before it are the previous run's. " +
      "Page with `since`. While a response body arrives, `received` and `ms` are what it has come to so far. A row " +
      "that came off the network carries `proto` (h2 / http/1.1), `conn` (connection id; equal ids " +
      "shared one) and `reused`; `pool` is the transport's connection/request/reuse/retry counters. " +
      "Headers, bodies, cookies and timing are NOT here — pass a row's `seq` to sk_net_detail.",
    usage: ["  net      [--since N]               the fetch / WebSocket / XHR log"],
    cli: (_rest, flags) => compact({ since: num(flags.since) }),
  },
  net_detail: {
    description:
      "Everything behind ONE sk_net row, asked for by its `seq`: the request (URL, method, the " +
      "headers the app passed, credentials, the body — text, form fields, or bytes) and the " +
      "response (status, headers, a body preview). A body is `encoding: utf8` text or `base64` " +
      "bytes (binary types such as application/ion are always base64), capped at 256 KB with " +
      "`truncated` set; the most recent ~12 MB of bodies are kept and an older one says " +
      "`evicted`. `cookies.sent` is the Cookie header the jar sent; `cookies.wire` the response's " +
      "Set-Cookie lines exactly as received (`cookies.set`, reconstructed from the jar, when there " +
      "is no wire copy) — script never sees either. `transport` has protocol, reused, " +
      "connectionId and the remote address. " +
      "`timing` has headersMs / bodyMs / failedMs; a WebSocket row answers with its socket: " +
      "protocol, close code and reason, and sent/received message counts.",
    usage: [
      "  net_detail <seq>                   headers, bodies, cookies and timing behind one",
      "                                     `net` row (also spelled net-detail)",
    ],
    cli: (rest, flags) => {
      const seq = num(rest[0]) ?? num(flags.seq);
      if (seq === undefined) die("net_detail needs a row's seq (from `net`): ctl net_detail 12");
      return { seq };
    },
  },
  net_cache: {
    description:
      "The disk HTTP cache under fetch, XHR and every <img>/font load: its " +
      "folder, cap, entries and size, whether this instance owns the folder (`writable`) and seals " +
      "entries (`sealed`), and the counters since start (hits, revalidated, stored, misses, " +
      'bypassed, evicted, errors). `op: "clear"` deletes every entry and answers `freed` (bytes). ' +
      "`null` when no cache is installed (SK_HTTP_CACHE=0, httpCache.maxMB 0, or no storage).",
    usage: ["  net_cache [stats|clear]            the disk HTTP cache: counters, or empty it"],
    cli: (rest, flags) => compact({ op: rest[0] ?? (flags.op as string | undefined) }),
  },
  net_frames: {
    description:
      "The messages of ONE WebSocket, asked for by the `seq` of any of its sk_net rows: number `n`, direction " +
      "(`sent`), time, size in bytes and the first 16 KB as `body` (utf8 text, or base64 for binary). The newest " +
      "500 per socket are kept, up to 1 MB; `dropped` counts the older ones. Page with `since`, starting from `next`.",
    usage: ["  net_frames <seq> [--since N]        the messages of a WebSocket (`seq` from `net`)"],
    cli: (rest, flags) => {
      const seq = num(rest[0]) ?? num(flags.seq);
      if (seq === undefined) die("net_frames needs the seq of a WebSocket row (from `net`): ctl net_frames 12");
      return compact({ seq, since: num(flags.since) });
    },
  },
  net_conditions: {
    description:
      "While this connection lasts: a slower or missing network and blocked URLs, for the app's fetch, " +
      "XMLHttpRequest, EventSource, WebSocket and image loads. Bandwidth is shared by all of it. A blocked " +
      "request fails without a connection. All of it is undone when the connection closes, or with --reset. " +
      "Without arguments it reports what is set.",
    usage: [
      "  net_conditions [none|offline|slow-3g|fast-3g]   while this connection lasts",
      "  net_conditions --latency 300 --download 2000 --upload 500   ms and kbit/s",
      '  net_conditions --block "*/ads/* tracker.example"            fail these URLs',
      "  net_conditions --reset",
    ],
    cli: (rest, flags) =>
      compact({
        preset: rest[0] ?? stringFlag(flags.preset),
        offline: flags.offline === true ? true : undefined,
        latency: num(flags.latency),
        download: num(flags.download),
        upload: num(flags.upload),
        block: stringFlag(flags.block),
        reset: flags.reset === true ? true : undefined,
      }),
  },
  net_har: {
    description:
      "Write the recorded requests, with bodies, timing and WebSocket messages, to an HTTP Archive (.har) that " +
      "browsers and other tools open. The values of cookies and of headers and URL parameters that carry " +
      "credentials are left out unless `sensitive` is set; bodies and messages are written as they are.",
    usage: ["  net_har <file.har> [--sensitive]    save the requests as an HTTP Archive"],
    cli: (rest, flags) => {
      const path = rest[0] ?? stringFlag(flags.path);
      if (!path) die("net_har needs a file to write: ctl net_har requests.har");
      return compact({ path: resolve(path), sensitive: flags.sensitive === true ? true : undefined });
    },
  },
  storage: {
    description:
      "localStorage / sessionStorage, read and written through the APP's own JS rather than the " +
      "host's disk layer — so what you see is what getItem() answers, pending writes included. " +
      "A host built without the `storages` feature answers with the error that says so, rather " +
      "than an empty table.",
    usage: ["  storage  [local|session] [list|set|remove|clear] [--key K] [--value V]"],
    cli: (rest, flags) =>
      compact({
        area: rest[0] || "local",
        op: rest[1] || "list",
        key: typeof flags.key === "string" ? flags.key : undefined,
        value: typeof flags.value === "string" ? flags.value : undefined,
      }),
  },
  indexeddb: {
    description:
      "Read-only IndexedDB inspection without opening/upgrading databases or running application JS. " +
      "list returns names/versions; schema returns stores, indexes, key paths and counts; records " +
      "returns bounded typed structured-clone previews, primary/index keys and an opaque nextCursor. " +
      "Blob bodies are not searched. Busy databases report an error to retry, never an upgrade.",
    usage: [
      "  indexeddb [list]                    database names and versions",
      "  indexeddb schema <database>         object stores and indexes",
      "  indexeddb records <database> <store> [--index NAME] [--after CURSOR]",
      "            [--limit N] [--search TEXT] bounded typed previews (maximum 100 records)",
    ],
    cli: (rest, flags) => {
      const op = rest[0] || stringFlag(flags.op) || "list";
      if (!["list", "schema", "records"].includes(op)) die("indexeddb op must be list, schema or records");
      const database = stringFlag(flags.database) ?? rest[1],
        store = stringFlag(flags.store) ?? rest[2];
      if (op !== "list" && database === undefined) die(`indexeddb ${op} needs a database name`);
      if (op === "records" && store === undefined) die("indexeddb records needs an object store name");
      const search = stringFlag(flags.search),
        after = stringFlag(flags.after);
      if (search !== undefined && [...search].length > 256) die("--search is limited to 256 characters");
      if (after !== undefined && (!/^[a-f0-9]*$/i.test(after) || after.length % 2 !== 0))
        die("--after must be the opaque hexadecimal nextCursor");
      return compact({
        op,
        database,
        store,
        index: stringFlag(flags.index),
        after,
        search,
        limit: integerFlag(flags.limit, "--limit", 1, 100),
      });
    },
  },
  "idb-edit": {
    description:
      "Edits IndexedDB through its own transactions: `set` replaces a record's value, `remove` deletes " +
      "a record, `clear` empties an object store and `delete` deletes a database. The delete of a " +
      "database the app keeps open waits until the app closes it, and the reply says so. Keys and values are JSON; " +
      '`{"date": ms}` and `{"binary": "hex"}` are Date and binary keys.',
    usage: [
      "  idb-edit set <database> <store> --key '1' --value '{\"done\":true}'",
      "  idb-edit remove <database> <store> --key '[\"a\",2]'",
      "  idb-edit clear <database> <store>   delete every record",
      "  idb-edit delete <database>",
    ],
    cli: (rest, flags) => {
      const [op, database, store] = rest;
      if (!op || !["set", "remove", "clear", "delete"].includes(op))
        die("idb-edit op must be set, remove, clear or delete");
      if (database === undefined) die(`idb-edit ${op} needs a database name`);
      if (op !== "delete" && store === undefined) die(`idb-edit ${op} needs an object store name`);
      const key = stringFlag(flags.key),
        value = stringFlag(flags.value);
      if ((op === "set" || op === "remove") && key === undefined) die(`idb-edit ${op} needs --key`);
      if (op === "set" && value === undefined) die("idb-edit set needs --value");
      return compact({ op, database, store, key, value });
    },
  },
  "clear-data": {
    description:
      "Deletes what the app stored, for good: `storage` (localStorage and sessionStorage), `indexeddb` " +
      "(every database; one the app has open is emptied and stays), `caches` (the HTTP cache) and " +
      "`permissions` (the answers given to its prompts). The reply lists what was cleared, the databases " +
      "deleted and emptied, and what could not be cleared, with the reason.",
    usage: ["  clear-data storage indexeddb caches permissions   any of the four"],
    cli: (rest) => {
      const known = ["storage", "indexeddb", "caches", "permissions"];
      const unknown = rest.find((name) => !known.includes(name));
      if (unknown !== undefined || rest.length === 0)
        die("clear-data takes one or more of: storage, indexeddb, caches, permissions");
      return Object.fromEntries(rest.map((name) => [name, true]));
    },
  },
  allocations: {
    description:
      "Bounded Rust allocator event capture: start/stop/status/snapshot, explicit scoped sites and " +
      "size classes, observed churn and capture-born survivors. Pointer-hash sampling is not " +
      "extrapolated; coverage states missing JS, JSC and native allocator hooks. Optional heap " +
      "counter is separate from captured events. Dropped events/partial rows make complete=false.",
    usage: [
      "  allocations [status|snapshot] [--category TEXT] [--site TEXT]",
      "              [--min-size N] [--max-size N] [--limit N]",
      "  allocations start [--sample-every N] [--max-events N] | stop",
    ],
    cli: (rest, flags) => {
      const op = rest[0] || stringFlag(flags.op) || "status";
      if (!["start", "stop", "status", "snapshot"].includes(op))
        die("allocations op must be start, stop, status or snapshot");
      const minSize = integerFlag(flags["min-size"] ?? flags.minSize, "--min-size"),
        maxSize = integerFlag(flags["max-size"] ?? flags.maxSize, "--max-size");
      if (minSize !== undefined && maxSize !== undefined && minSize > maxSize) die("--min-size exceeds --max-size");
      return compact({
        op,
        minSize,
        maxSize,
        category: stringFlag(flags.category),
        site: stringFlag(flags.site),
        sampleEvery: integerFlag(flags["sample-every"] ?? flags.sampleEvery, "--sample-every", 1, 4096),
        maxEvents: integerFlag(flags["max-events"] ?? flags.maxEvents, "--max-events", 1024, 65536),
        limit: integerFlag(flags.limit, "--limit", 1, 2000),
      });
    },
  },
  sources: {
    description: "The JavaScript contexts of the app: main, worker:<id> and isolate:<id>. heap takes one.",
    usage: ["  sources                             main, and each live worker and isolate"],
    cli: () => ({}),
  },
  heap: {
    description:
      "JavaScript heap snapshots of the window, a worker or an isolate. take collects garbage and " +
      "records every object (the source stands still for pauseMs); summary adds them up by " +
      "constructor with shallow and retained bytes; objects lists the instances of one; retainers " +
      "gives the paths that keep one alive. base compares with an earlier snapshot of the same " +
      "source, detached keeps to elements that are in no window. The app holds the last eight " +
      "snapshots until clear.",
    usage: [
      "  heap     take [main|worker:ID|isolate:ID] | list | clear [SOURCE] | drop [--snapshot N]",
      "  heap     summary [--snapshot N] [--base N | --detached] [--limit N]",
      "  heap     objects <constructor> [--snapshot N] [--base N | --detached] [--limit N]",
      "  heap     retainers <node> [--snapshot N] [--limit N]",
    ],
    cli: (rest, flags) => {
      const op = rest[0] || stringFlag(flags.op) || "list";
      const ops = ["list", "take", "summary", "objects", "retainers", "read", "drop", "clear"];
      if (!ops.includes(op)) die(`heap op must be one of ${ops.join(", ")}`);
      const name = op === "objects" ? (rest[1] ?? stringFlag(flags.name)) : undefined;
      if (op === "objects" && !name) die("heap objects needs a constructor: heap objects Map");
      const node = op === "retainers" ? integerFlag(rest[1] ?? flags.node, "the node id") : undefined;
      if (op === "retainers" && node === undefined) die("heap retainers needs a node id, from heap objects");
      const base = integerFlag(flags.base, "--base", 1);
      const detached = flags.detached ? true : undefined;
      if (base !== undefined && detached) die("--base and --detached cannot be combined");
      return compact({
        op,
        source: ["take", "clear"].includes(op) ? (rest[1] ?? stringFlag(flags.source)) : undefined,
        snapshot: integerFlag(flags.snapshot, "--snapshot", 1),
        base,
        detached,
        name,
        node,
        limit: integerFlag(flags.limit, "--limit", 1, 1000),
        offset: integerFlag(flags.offset, "--offset"),
      });
    },
  },
  dialog: {
    description:
      "The dialogs waiting for an answer — <input type=file>, the File System Access pickers, " +
      "<a download>'s Save As, and the app's permission prompt — when the app runs with " +
      "SK_DIALOGS=scripted (nothing reaches the OS then). `list` names each one ({id, window, " +
      "what, kind, ...}: a file dialog's multiple, filters, startIn, suggestedName, title; a question's " +
      '(kind "ask") instruction and buttons); `answer` finishes a file dialog with absolute ' +
      "paths, checked as the OS dialog would check them; `choose` presses a question's button " +
      '(its label, e.g. "Allow", or its index); `cancel` dismisses either, as Esc would. ' +
      "Without SK_DIALOGS=scripted every dialog is real and this command refuses.",
    usage: [
      "  dialog   [list]                     dialogs waiting for an answer (SK_DIALOGS=scripted)",
      "  dialog   answer <id> <path>...      answer a file dialog with absolute paths",
      "  dialog   choose <id> <button>       press a question's button (label or index)",
      "  dialog   cancel <id>                dismiss one, as Esc would",
    ],
    cli: (rest, flags) => {
      const op = rest[0] || "list";
      const flagged = num(flags.id);
      const id = flagged ?? num(rest[1]);
      if (op !== "list" && id === undefined) die(`dialog ${op} needs the dialog's id`);
      const listed = rest.slice(flagged === undefined ? 2 : 1);
      if (op === "choose") {
        const button = typeof flags.button === "string" ? flags.button : listed.join(" ");
        if (!button) die("dialog choose needs a button: its label or its index");
        return compact({ op, id, button });
      }
      const paths = typeof flags.paths === "string" ? flags.paths : listed.length ? listed.join("|") : undefined;
      if (op === "answer" && paths === undefined) die("dialog answer needs at least one path");
      return compact({ op, id, paths });
    },
  },
  isolates: {
    description:
      "List running isolates with their grants, limits, partition usage and shared pools, and lingering VM threads.",
    usage: ["  isolates                            running isolates and lingering VM threads"],
    cli: () => ({}),
  },
  permissions: {
    description:
      "The app's permissions: every capability's state (granted / denied / prompt / unsupported), " +
      "the answers stored for the app's own prompt (microphone: allow / block, and when) and the " +
      "file they live in (permissions.json in the app's storage folder). `reset` forgets a stored " +
      "answer, so the next getUserMedia shows the prompt again. That and the app's own " +
      'appPermissions.request("microphone") are the ways back after Block. It changes a real ' +
      "decision on any host, scripted or not.",
    usage: [
      "  permissions [list]                  states, stored answers, where they are kept",
      "  permissions reset [name]            forget an answer (all of them without a name)",
    ],
    cli: (rest, flags) =>
      compact({
        op: rest[0] || "list",
        name: typeof flags.name === "string" ? flags.name : rest[1],
      }),
  },
  power: {
    description:
      "List awake holds with their reason, level, owner, age in milliseconds and backend. Read or override the power scheme and CPU pressure for this app. `system` restores the native value.",
    usage: [
      "  power                              live holds, current state and overrides",
      "  power --scheme saving --pressure serious",
      "  power --scheme system --pressure system",
    ],
    cli: (_rest, flags) =>
      compact({
        scheme: stringFlag(flags.scheme),
        pressure: stringFlag(flags.pressure),
      }),
  },
  media: {
    description:
      "Emulate orientation, prefers-contrast, forced-colors, inverted-colors or scripting. Use system to restore the native value.",
    usage: ["  media --feature prefers-contrast --value more", "  media --feature orientation --value system"],
    cli: (_rest, flags) => compact({ feature: stringFlag(flags.feature), value: stringFlag(flags.value) }),
  },
  effects: {
    description:
      "`--shading` effects: the effects.json schemas the host loaded (built-ins and the app's own), and " +
      "every element painting one with its declared text, resolved parameters and the rules that declare " +
      "it. `set` overrides an element's `--shading` inline, live, and answers the advisories the value " +
      "raises; `reset` puts back what the app had.",
    usage: [
      "  effects [list]                      schemas and the elements using them",
      "  effects painted                     last frame\u0027s effect clocks and effective quality slots",
      "  effects node --node N               one element's effect",
      "  effects set --node N --value TEXT   override live, e.g. --value 'frost(0.6, 14px)'",
      "  effects reset --node N              drop the override",
    ],
    cli: (rest, flags) =>
      compact({
        op: rest[0] || "list",
        node: num(flags.node ?? rest[1]),
        value: stringFlag(flags.value),
      }),
  },
  raise: {
    description:
      "Bring the addressed window to the front. The ONLY command here that deliberately takes " +
      "focus — SK_DEVTOOLS_RAISE=off in the target's environment suppresses the activation, for " +
      "an automated run on a machine somebody is using.",
    usage: ["  raise                              bring the window to the front"],
    cli: () => ({}),
  },
  awake: {
    description:
      "Keep the app awake while this connection lasts: no idle pacing, a frame every refresh, and a " +
      "visible page even when the window is covered or minimised. A timeline recording takes the " +
      "same hold. Without on/off it lists the holds in force.",
    usage: [
      "  awake                              the holds in force",
      "  awake on                           hold the app awake until `awake off` or disconnect",
      "  awake off                          release this connection's hold",
    ],
    cli: (rest) => compact({ on: rest[0] === "on" ? true : rest[0] === "off" ? false : undefined }),
  },
  components: {
    description:
      "The Vue or Svelte component tree with each component's root elements. `detail` reads one " +
      "component's props, state, computed values, Pinia stores and emitted events; `edit` sets a " +
      "value in its props, setup state or data; `stores` lists the Pinia stores with state and " +
      "getters; `store-edit` sets a store's state; `owner` names the component rendering an element.",
    usage: [
      "  components [tree]                   the component tree",
      "  components detail --component N     one component's values",
      "  components edit --component N --section props --path label --value '\"Pears\"'",
      "  components stores                   the Pinia stores",
      "  components store-edit --store cart --path items --value 7",
      "  components owner --node N           the component rendering an element",
    ],
    cli: (rest, flags) =>
      compact({
        op: rest[0] || "tree",
        component: num(flags.component),
        store: stringFlag(flags.store),
        section: stringFlag(flags.section),
        path: stringFlag(flags.path),
        value: stringFlag(flags.value),
        node: num(flags.node),
      }),
  },
  issues: {
    description:
      "Unsupported or ignored CSS (from the compiler and the host), host advisories and " +
      "deprecations, each once, with its file:line, the elements it hits and its sk-check page.",
    usage: ["  issues                             the app's findings"],
    cli: () => ({}),
  },
  "dom-edit": {
    description:
      "Edit the live tree, not the source: set, remove or rename an attribute, set text or the class " +
      "list, delete, duplicate or replace an element's HTML; or read its outerHTML or a unique " +
      "selector. Each edit answers the request that undoes it.",
    usage: [
      "  dom-edit attr --node N --name data-x --value on",
      "  dom-edit remove-attr --node N --name data-x",
      "  dom-edit html --node N --value '<b>hi</b>'",
      "  dom-edit scroll-into-view --node N",
      "  dom-edit outer-html --node N",
    ],
    cli: (rest, flags) => {
      if (!rest[0]) die("dom-edit needs an op, e.g. attr or outer-html");
      return compact({
        op: rest[0],
        node: num(flags.node),
        name: stringFlag(flags.name),
        to: stringFlag(flags.to),
        value: stringFlag(flags.value),
      });
    },
  },
  "force-state": {
    description:
      "Hold :hover, :active, :focus, :focus-visible, :focus-within, :checked or :disabled on an " +
      "element as if the user caused it, until cleared or the connection closes.",
    usage: ["  force-state --node N hover,active   force states", "  force-state --node N                clear them"],
    cli: (rest, flags) => compact({ node: num(flags.node), states: rest[0] ?? "" }),
  },
  emulate: {
    description:
      "While this connection lasts: a window size, a device pixel ratio, a slower main thread (CPU " +
      "throttling), animations that move on by a fixed time per frame and media features such as prefers-color-scheme and prefers-reduced-motion. All of " +
      "it is undone when the connection closes, or with --reset; `sk ctl` stays connected with --hold.",
    usage: [
      "  emulate --width 390 --height 844 --hold    resize the content until Ctrl+C",
      "  emulate --dpr 2                     render at two device pixels per CSS px (0: the display's)",
      "  emulate --cpu 4                     main-thread work 4x slower",
      "  emulate --frame 20 --hold           every frame moves CSS animations on by 20 ms",
      "  emulate --feature prefers-color-scheme --value dark",
      "  emulate --reset                     undo all of it",
    ],
    cli: (_rest, flags) =>
      compact({
        width: numberFlag(flags.width, "--width"),
        height: numberFlag(flags.height, "--height"),
        dpr: numberFlag(flags.dpr, "--dpr"),
        cpu: numberFlag(flags.cpu, "--cpu"),
        frame: numberFlag(flags.frame, "--frame"),
        feature: stringFlag(flags.feature),
        value: stringFlag(flags.value),
        reset: flags.reset === true ? true : undefined,
      }),
  },
  rendering: {
    description:
      "Overlays drawn over the window while this connection lasts: flashes on what a frame repainted " +
      "(`paint`) and on elements layout moved (`shifts`), outlines of layers, backdrop readers and " +
      "effects (`layers`) and of hit-test boxes with pointer listeners (`hits`), and a frame meter " +
      "(`meter`). Without arguments it reports what is on; screenshots by render_to_image show them.",
    usage: [
      "  rendering paint meter --hold        exactly these overlays, until Ctrl+C",
      "  rendering --reset                   none",
    ],
    cli: (rest, flags) => {
      if (flags.reset === true) return { reset: true };
      const known = ["paint", "shifts", "layers", "hits", "meter"];
      const unknown = rest.find((name) => !known.includes(name));
      if (unknown !== undefined) die(`rendering takes ${known.join(", ")}, not \`${unknown}\``);
      return rest.length ? Object.fromEntries(known.map((name) => [name, rest.includes(name)])) : {};
    },
  },
} satisfies Record<string, Cli>;

export interface McpTool {
  name: string;
  description: string;
  inputSchema: {
    type: "object";
    properties: Record<string, { type: string; description: string; items?: { type: "string" } }>;
    required?: string[];
  };
  build: (args: Record<string, unknown>) => Record<string, unknown>;
}

export const toolName = (cmd: string): string =>
  cmd === "drag-files" || cmd === "drag-document" ? `sk_${cmd.replace("-", "_")}` : `sk_${cmd}`;

export function bind(COMMANDS: CommandSpec[]) {
  function mcpTools(): McpTool[] {
    return COMMANDS.map((spec) => {
      const names = Object.keys(spec.args);
      const required = names.filter((n) => spec.args[n]!.required);
      const properties: McpTool["inputSchema"]["properties"] = {};
      for (const n of names) {
        const arg = spec.args[n]!;
        properties[n] = { type: arg.type, description: arg.description, ...(arg.items ? { items: arg.items } : {}) };
      }
      properties.window = { type: WINDOW_ARG.type, description: WINDOW_ARG.description };
      return {
        name: toolName(spec.cmd),
        description: spec.description,
        inputSchema: {
          type: "object" as const,
          properties,
          ...(required.length ? { required } : {}),
        },
        build: (args: Record<string, unknown>) => {
          const wire: Record<string, unknown> = { cmd: spec.cmd, ...spec.mcp };
          for (const n of [...names, "window"]) if (args[n] !== undefined) wire[n] = args[n];
          return wire;
        },
      };
    });
  }

  const commandNames = (): string[] => COMMANDS.map((c) => c.cmd);

  function usageBlock(): string {
    return COMMANDS.flatMap((c) => c.usage).join("\n");
  }

  /** Split actual CLI argv using the same boolean arguments the MCP schema exposes. */
  function splitArgs(argv: string[]): { positional: string[]; flags: Flags } {
    const switches = new Set([
      "json",
      "help",
      "hold",
      "no-statements",
      ...COMMANDS.flatMap((spec) =>
        Object.entries(spec.args)
          .filter(([, arg]) => arg.type === "boolean")
          .map(([name]) => name),
      ),
    ]);
    const positional: string[] = [];
    const flags: Flags = {};
    for (let i = 0; i < argv.length; i++) {
      const value = argv[i]!;
      if (!value.startsWith("--")) positional.push(value);
      else {
        const name = value.slice(2);
        const type = COMMANDS.find((spec) => spec.cmd === positional[0])?.args[name]?.type;
        const isSwitch = type ? type === "boolean" : switches.has(name);
        flags[name] = isSwitch ? true : (argv[++i] ?? "");
      }
    }
    return { positional, flags };
  }

  function buildRequest(argv: string[], flags: Flags): Record<string, unknown> {
    const [cmd, ...rest] = argv;
    const spec = COMMANDS.find((c) => c.cmd === cmd || (cmd !== undefined && (c.aliases ?? []).includes(cmd)));
    if (!spec) die(`unknown command \`${cmd}\``);
    return { cmd: spec.cmd, ...spec.cli(rest, flags) };
  }

  return { mcpTools, commandNames, usageBlock, splitArgs, buildRequest };
}
