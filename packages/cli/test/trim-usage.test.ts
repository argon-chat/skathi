// Which features a finished bundle can reach. A wrong "unused" ships an app that breaks, so most cases are ways to
// reach a feature that must keep it.

import { describe, expect, test } from "bun:test";
import { join, resolve } from "node:path";
import { chooseParts } from "../cli/trim/plan";
import { readUsage, type AppCode } from "../cli/trim/usage";
import { RUNTIME_SRC_DIR } from "../runtime-path";
import type { RawSourceMap } from "../sourcemap";

const PARTS = [
  { id: 128, name: "webgpu", shown: "WebGPU", names: ["gpu", "webgpu", "GPU*"] },
  { id: 129, name: "webaudio", shown: "Web Audio", names: ["AudioContext", "webkitAudioContext", "MediaStream*"] },
  { id: 130, name: "lottie", shown: "Lottie", names: ["<lottie>", "<sk-sticker>"] },
];

const usageOf = (code: string, more: Partial<AppCode> = {}) =>
  readUsage({ root: "/app", scripts: [{ name: "app.js", code }], files: [], known: new Set(), ...more }, PARTS);
const usedBy = (code: string) => [...usageOf(code).used.keys()].sort();

describe("a name in the app's code keeps its part", () => {
  const cases: [string, string, string[]][] = [
    ["a member", "navigator.gpu.requestAdapter()", ["webgpu"]],
    ["a destructured member", "const { gpu: g } = navigator; g.requestAdapter()", ["webgpu"]],
    ["one of many constants", "x({ usage: GPUBufferUsage.COPY_DST })", ["webgpu"]],
    ["a literal key", 'const A = window["AudioContext"]; new A()', ["webaudio"]],
    ["an element", 'h("lottie", { src })', ["lottie"]],
    ["an element inside a longer string", 'parse("<p><sk-sticker/></p>")', ["lottie"]],
    ["an element in capitals", 'document.createElement("LOTTIE")', ["lottie"]],
    ["an element in pieces", 'const p = "sk-"; h(`${p}${big ? "sticker" : "button"}`)', ["lottie"]],
    ["a template", "h(`lottie`)", ["lottie"]],
    ["a key in pieces", 'const A = window["Audio" + "Context"]', ["webaudio"]],
    ["a key from a list", '["Audio", "webkitAudio"].some((p) => window[p + "Context"])', ["webaudio"]],
    ["other words", 'const gpuName = "a lottieplayer"; GPU; x.AudioContexts; Lottie', []],
  ];
  for (const [what, code, parts] of cases) test(what, () => expect(usedBy(code)).toEqual(parts));
});

describe("code that can make up a name is a doubt", () => {
  const doubtful: [string, string][] = [
    ["eval", "eval(x)"],
    ["indirect eval", "(0, eval)(x)"],
    ["eval under another name", "const e = eval; e(x)"],
    ["window.eval", "window.eval(x)"],
    ["new Function", 'new Function("a", x)'],
    ["Function through the global object", "globalThis.Function(x)()"],
    ["the constructor of async functions", "const F = (async () => {}).constructor; new F(x)"],
    ["it by its prototype", "Object.getPrototypeOf(async function () {}).constructor(x)"],
    ["it taken apart", "const { constructor: F } = Object.getPrototypeOf(async function () {}); new F(x)"],
    ["the constructor of a named function", "const f = async () => {}; new f.constructor(x)"],
    ["Function under another name", "const F = Function; F(x)()"],
    ["Function, called by a member", "Function.call(null, x)()"],
    ["Reflect.construct", "Reflect.construct(Function, [x])()"],
    ["Worker under another name", "const W = globalThis.Worker || Other; new W(url)"],
    ["Worker from the global object", "const { Worker: W } = globalThis; new W(url)"],
    ["Worker by a literal key", 'new window["Worker"](url)'],
    ["a class that extends Worker", "class W extends Worker {} new W(url)"],
    ["Worker passed on", "makePool(Worker)"],
    ["importScripts", 'importScripts("https://example.com/lib.js")'],
    ["an element's name with a known start", "h(`sk-${kind}`)"],
    ["an element's name as a sum", 'h("SK-" + kind)'],
    ["markup with an element's name", "el.innerHTML = `<b>${text}</b><sk-${kind}>`"],
    ["import()", "import(url)"],
    ["a worker by URL", "new Worker(url)"],
    ["a worker from a blob", "new Worker(URL.createObjectURL(blob))"],
    ["a worker that is not in the app", 'new Worker("https://example.com/w.js")'],
    ["window[name]", "function f(name) { return window[name] } g(f)"],
    ["navigator[name]", "g((name) => navigator[name])"],
    ["a global behind a variable", "const w = typeof window < 'u' ? window : self; g((n) => w[n])"],
    ["a global passed to a function", "function f(root) { g((n) => root[n]) } f(globalThis)"],
    ["a global in a property", "const env = { root: self }; g((n) => env.root[n])"],
    ["a global from a function", "const get = () => globalThis; g((n) => get()[n])"],
    ['Function("return this")()', 'const root = Function("return this")(); g((n) => root[n])'],
    ["ownerDocument.defaultView", "g((el, n) => el.ownerDocument.defaultView[n])"],
    ["a global the script adds to", "globalThis.self = 1; window.app = 2; const w = globalThis; g((n) => w[n])"],
    ["a prefix a part shares", "g((n) => window[`webkit${n}`])"],
    ["Reflect.get", "g((n) => Reflect.get(window, n))"],
    ["Object.keys", "for (const k of Object.keys(globalThis)) g(k)"],
    ["for in", "for (const k in window) g(k)"],
    ["a copy", "g({ ...window })"],
    ["a reassigned key", 'let k = "a"; k = x; window[k]'],
    ["a key by destructuring", "const { [k]: v } = window"],
    ["a global in a list", "const all = [window]; g((n) => all[0][n])"],
    ["a global in an object made of parameters", "function f(root) { return { root } } g((n) => f(window).root[n])"],
    ["a global given to unknown code", "g(window)"],
    ["a global returned by a nameless function", "g(() => window)"],
    ["a global copied into an object", "g(Object.assign({}, window))"],
    ["a global written to and passed on", "g(Object.assign(window, { a: 1 }))"],
    ["a global as this", "function f(n) { const self = this; return self[n] } g((n) => f.call(window, n))"],
    ["a global taken out of an object", "const env = { root: self }; const { root } = env; g((n) => root[n])"],
    ["the this of a plain call", "const root = (function () { return this })(); g((n) => root[n])"],
    ["a list of keys that is written to", 'const keys = ["a"]; keys[0] = x; for (const k of keys) window[k]'],
    ["a list of keys that grows", 'const keys = ["a"]; keys.push(x); for (const k of keys) window[k]'],
    [
      "a list of keys with another name",
      'const keys = ["a"]; const l = keys; l.push(x); for (const k of keys) window[k]',
    ],
    ["skathi:isolator", "__sk_std.isolator.Isolate"],
    ["skathi:ffi", "__sk_std.ffi.dlopen"],
  ];
  for (const [what, code] of doubtful) test(what, () => expect(usageOf(code).doubts).not.toEqual([]));
});

describe("code whose names are known is not", () => {
  const clear: [string, string][] = [
    ["a constant key", 'const KEY = "__app__"; window[KEY] = 1'],
    ["a key only ever given as a literal", 'const set = (k, v) => { globalThis[k] = v }; set("__a", 1); set("__b", 2)'],
    ["a prefix no part shares", "g((n) => window[`__app_${n}`])"],
    ["a symbol", 'const k = Symbol.for("app"); globalThis[k] = 1'],
    ["another object", "const w = {}; g((n) => w[n])"],
    ["a local named window", "g((window, n) => window[n])"],
    ["Function as a type", "const props = { f: Function, g: [String, Function] }; f instanceof Function"],
    ["Function's prototype", "Function.prototype.toString.call(f)"],
    ["a look for Worker", 'if (typeof Worker !== "undefined" && globalThis.Worker) f()'],
    ["a constructor compared", "const f = () => {}; x.constructor === f.constructor"],
    ["other strings put together", "f(`s${n}`, `skip ${n}`, `<b>${n}`, 'load' + n, n + 'sk-')"],
    ['Function("return this")', 'const root = Function("return this")(); root.setTimeout(f)'],
    ["a method named eval", "math.eval(x)"],
    ["a list of keys only read", 'const keys = ["a", "b"]; f(keys.length, keys[0]); for (const k of keys) window[k]'],
    ["a global only written to", "Object.assign(window, { a: 1 }), f()"],
    ["a function of the host with its this", "const get = fetch.bind(window)"],
    ["a listener on a global", 'g.addEventListener(window, "resize", f)'],
    ["a global as the this of a handler", "function f(e) { e.root = this } f.call(window, event)"],
    ["a global passed on", 'function on(t, n) { t.addEventListener(n, f) } on(window, "resize")'],
  ];
  for (const [what, code] of clear) test(what, () => expect(usageOf(code)).toEqual({ used: new Map(), doubts: [] }));

  test("a script of the app", () => {
    const code = 'const url = "/_vn/fs/1/w.js"; new Worker(url, { type: "module" }); importScripts(url)';
    expect(usageOf(code, { known: new Set(["_vn/fs/1/w.js"]) }).doubts).toEqual([]);
  });
});

test("scripts and pages among the assets count as the app's code", () => {
  const files = [
    { name: "workers/w.js", code: "self.navigator.gpu" },
    { name: "help.html", code: "<script>new AudioContext()</script>" },
  ];
  expect([...usageOf("", { files }).used]).toEqual([
    ["webgpu", "gpu in workers/w.js"],
    ["webaudio", "AudioContext in help.html"],
  ]);
});

describe("the scripts of a page among the assets are read as code", () => {
  const doubtsOf = (code: string) => usageOf("", { files: [{ name: "help.html", code }] }).doubts;
  const doubtful: [string, string][] = [
    ["an inline script", "<p>a</p>\n<script>window[name]</script>"],
    ["a handler", `<body onload="window[name]">`],
    ["a handler without quotes", "<img src='a.png' onerror=eval(name)>"],
    ["a handler that uses a script", "<b onclick='f(name)'></b><script>function f(n) { return window[n] }</script>"],
    ["a handler with entities", `<b onclick="window[&quot;g&quot; + x]"></b>`],
    ["a script of another site", `<script type="module" src="https://example.com/a.js"></script>`],
    ["a javascript: link", `<a href="javascript:f()">a</a>`],
  ];
  for (const [what, code] of doubtful) test(what, () => expect(doubtsOf(code)).not.toEqual([]));

  test("a page whose names are known", () => {
    const page = `<script src="a.js"></script><script>const f = (e) => e.x</script><b onclick="f(event)">window[name]</b>`;
    expect(doubtsOf(page)).toEqual([]);
  });
});

test("the runtime's own code does not count, a skathi: module does", () => {
  // Line 1 is the renderer's, line 2 a module the app imports, line 3 the app's.
  const map = {
    version: 3,
    sources: [join(RUNTIME_SRC_DIR, "canvas.ts"), join(RUNTIME_SRC_DIR, "std", "gpu.ts"), resolve("/app/src/main.ts")],
    mappings: "AAAA;ACAA;ACAA",
  } as RawSourceMap;
  const at = (code: string) =>
    usageOf("", { root: resolve("/app"), scripts: [{ name: "app.js", code, map: { map, dir: "/" } }] });
  expect(at("navigator.gpu; eval(x)")).toEqual({ used: new Map(), doubts: [] });
  expect([...at("\nnavigator.gpu").used]).toEqual([["webgpu", "gpu in skathi:gpu:1"]]);
  expect([...at("\n\nnavigator.gpu").used]).toEqual([["webgpu", "gpu in src/main.ts:1"]]);
});

test('"keep" and "remove" win over the code, and a doubt keeps the rest', () => {
  const pick = (code: string, keep: string[], remove: string[]) => {
    const { removed, kept, forced } = chooseParts(PARTS, usageOf(code), { keep, remove });
    return [removed.map((p) => p.name), kept.map((k) => k.part.name), forced.map((f) => f.part.name)];
  };
  expect(pick("navigator.gpu", [], [])).toEqual([["webaudio", "lottie"], ["webgpu"], []]);
  expect(pick("navigator.gpu", ["lottie"], ["webgpu"])).toEqual([["webgpu", "webaudio"], ["lottie"], ["webgpu"]]);
  expect(pick("eval(x)", [], ["lottie"])).toEqual([["lottie"], ["webgpu", "webaudio"], []]);
});
