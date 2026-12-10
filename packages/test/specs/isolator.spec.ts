import { afterAll, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { launch, REPO, TARGET } from "../src/index";

const app = await launch({ app: "packages/test/apps/isolator/src/main.ts", label: "isolator" });
afterAll(() => app.close());

async function run(source: string, timeout = 30_000): Promise<unknown> {
  await app.eval(`globalThis.__skIsoResult = ""; (async () => {
    const { isolator, Isolate, IsolateModule, IsolateError, IsolateLevel } = __SK_TEST_ISOLATION__;
    const create = options => isolator.create({level: IsolateLevel.Moderate, ...options});
    ${source}
  })().then(v => globalThis.__skIsoResult = JSON.stringify({value:v}),
    e => globalThis.__skIsoResult = JSON.stringify({error:String(e), stack:String(e?.stack)})); "started"`);
  const until = Date.now() + timeout;
  while (Date.now() < until) {
    const raw = await app.eval("globalThis.__skIsoResult || ''");
    if (raw) {
      const result = JSON.parse(String(raw)) as { error?: string; stack?: string; value?: unknown };
      if (result.error) throw new Error(result.error + "\n" + result.stack);
      return result.value;
    }
    await Bun.sleep(20);
  }
  throw new Error("The isolate operation did not settle");
}

test("reports the available level and rejects unavailable grants before creation", async () => {
  expect(
    await run(`
    const codes=[];
    for (const options of [{level:"realm"},{level:"process"},{net:{}},{fs:{}},{modules:["skathi:fs"]},{modules:["skathi:process"]}]) {
      try { await create(options); } catch(e) { codes.push([e instanceof IsolateError, e.code]); }
    }
    return [isolator.supports("vm").memoryLimit,isolator.supports("vm").available,
      isolator.supports("realm").available,isolator.supports("process").available,codes,isolator.list().length];
  `),
  ).toEqual([
    "soft",
    true,
    false,
    false,
    [...Array.from({ length: 5 }, () => [true, "unsupported"]), [true, "denied"]],
    0,
  ]);
});

test("imports modules, resolves dependencies and clones data across the VM boundary", async () => {
  expect(
    await run(`
    const i=await create({name:"math",modules:["skathi:numeric"],resolve: (s, r) =>
      s==="dep" ? {source:"export const a=3",url:"plugin:dep"} : null});
    try {
      i.define("main",{source:"import {a} from 'dep'; import {u8} from 'skathi:numeric'; export const z=4; export {a}; export default 1; export function value(x){return a+x}",url:"plugin:main"});
      const m=await i.import("main");
      let denied; try { await i.evaluate("import('skathi:os')"); } catch(e) { denied = String(e).includes("skathi:os"); }
      i.define("bad","import 'skathi:fs'; export const ok = true");
      let missing; try { await i.import("bad"); } catch(e) { missing=[e.code,e instanceof IsolateError]; }
      return [i instanceof Isolate, m instanceof IsolateModule,i.name,i.level,i.state,
        isolator.list().includes(i),m.exports,await m.get("z"),await m.call("value",2),
        await i.evaluate("typeof Worker + '/' + typeof fetch"),denied,missing];
    } finally { await i.terminate(); }
  `),
  ).toEqual([
    true,
    true,
    "math",
    "vm",
    "running",
    true,
    ["a", "default", "value", "z"],
    4,
    5,
    "undefined/undefined",
    true,
    ["module", true],
  ]);
}, 60_000);

test("1000 isolate and worker lifecycles release their callback slots and OS threads", () => {
  const name = "stdlib::isolator::churn::agent_lifetimes";
  const result = spawnSync(
    "cargo",
    ["test", "--target", TARGET, "-p", "sk-app", "--lib", name, "--", "--ignored", "--exact", "--nocapture"],
    {
      cwd: REPO,
      encoding: "utf8",
      windowsHide: true,
      timeout: 900_000,
    },
  );
  expect(result.status, result.stdout + result.stderr).toBe(0);
  expect(result.stdout).toContain("1 passed");
  for (const line of result.stdout.split("\n").filter((line) => line.includes("bytes per cycle"))) console.log(line);
}, 920_000);

test("exports follows the module namespace across declarations, aliases, and star re-exports", async () => {
  const result = await run(`
    const i = await create({});
    try {
      i.define("dep", "export const z = 1, hidden = 2; export default 99;");
      i.define("surface", "export default 3; export * from 'dep'; export {z as A} from 'dep'; export {z as '20', z as '3'} from 'dep'; export function then(){ throw Error('export called during import') }");
      i.define("observer", "import * as ns from 'surface'; export const keys = Object.keys(ns)");
      const m = await i.import("surface");
      const keys = await (await i.import("observer")).get("keys");
      return [m.exports, keys, await m.get("default"), await m.get("A")];
    } finally { await i.terminate(); }
  `);
  const names = ["20", "3", "A", "default", "hidden", "then", "z"];
  expect(result).toEqual([names, names, 3, 1]);
});

test("native pure modules and their TypeScript exports run inside the isolate", async () => {
  expect(
    await run(`
    const names = ["binary","collections","encoding","numeric","text","time","toml","units"];
    const i = await create({modules: names.map(x => "skathi:" + x)});
    try {
      i.define("check", [
        "import {CRC32} from 'skathi:binary'; import {BitSet} from 'skathi:collections';",
        "import {Base64} from 'skathi:encoding'; import {u8} from 'skathi:numeric';",
        "import {TextDiff} from 'skathi:text'; import {TimeSpan} from 'skathi:time';",
        "import {TOML} from 'skathi:toml'; import {DataSize} from 'skathi:units';",
        "export async function test(){ return [CRC32.compute(new TextEncoder().encode('123456789')),",
        "new BitSet(8).set(1).count(),Base64.encode(new Uint8Array([5])),u8.saturating(999),",
        "(await TextDiff.changesAsync('foo','bar')).length,TimeSpan.fromSeconds(2).totalMilliseconds,",
        "Number(TOML.parse('n = 9').n),DataSize.bytes(1536).to('KiB')]; }"
      ].join(" "));
      return await (await i.import("check")).call("test");
    } finally { await i.terminate(); }
  `),
  ).toEqual([0xcbf43926, 1, "BQ==", 255, 1, 2000, 9, 1.5]);
});

test("relative requests carry their referrer and denied imports carry the module error code", async () => {
  expect(
    await run(`
    const i = await create({resolve:(key,from)=> {
      if(key === "./config") return {source:"export {default} from './leaf'",url:from+"/config"};
      if(key === "./leaf") return "export default "+JSON.stringify(from);
      return null;
    }});
    try {
      for (const parent of ["first","second"]) i.define(parent,"export {default} from './config'");
      const a=await (await i.import("first")).get("default"), b=await (await i.import("second")).get("default");
      i.define("sk-isolate:1","export default 3");
      return [a,b,await (await i.import("sk-isolate:1")).get("default"),await i.evaluate("import('skathi:os').catch(e => [e.name,e.code])"),await i.evaluate("import('./missing').catch(e => e.message.includes('./missing'))")];
    } finally { await i.terminate(); }
  `),
  ).toEqual(["first/config", "second/config", 3, ["IsolateError", "module"], true]);
});

test("uncaught errors and messages queued before close reach the app as native events", async () => {
  expect(
    await run(`
    const i=await create({});
    try {
      const result=[];
      const errors = new Promise(ok=>i.onerror=e=>{
        result.push([e instanceof ErrorEvent,e.error.name,e.message]);
        if(result.length===3)ok();
      });
      await i.evaluate("setTimeout(()=>{throw Error('timer')},1); queueMicrotask(()=>{throw Error('microtask')}); Promise.reject(Error('rejection')); 0");
      await errors;
      const message = new Promise(ok=>i.onmessage=e=>ok([e instanceof MessageEvent,e.data]));
      await i.evaluate("postMessage(42); close()").catch(()=>{});
      return [result.sort((a,b)=>a[2].localeCompare(b[2])),await message];
    } finally { await i.terminate(); }
  `),
  ).toEqual([["microtask", "rejection", "timer"].map((s) => [true, "Error", s]), [true, 42]]);
}, 60_000);

test("resizable buffers keep their bytes across transfer and detach at the sender", async () => {
  expect(
    await run(`
    const i=await create({});
    try {
      await i.evaluate("onmessage=e=>postMessage([e.data.resizable,e.data.maxByteLength,new Uint8Array(e.data)[1]]); 0");
      const original=new ArrayBuffer(3,{maxByteLength:32});new Uint8Array(original)[1]=42;
      const message=new Promise(ok=>i.onmessage=e=>ok(e.data));i.postMessage(original,[original]);
      return [original.byteLength,await message];
    } finally {await i.terminate();}
  `),
  ).toEqual([0, [true, 32, 42]]);
});

test("the installed scope has exactly the allowed own string keys", async () => {
  const names = (
    "AbortController AbortSignal AggregateError Array ArrayBuffer AsyncDisposableStack Atomics BigInt BigInt64Array BigUint64Array " +
    "Boolean DOMException DataView Date DisposableStack Error EvalError Event EventTarget FinalizationRegistry " +
    "Float16Array Float32Array Float64Array Function Infinity Int16Array Int32Array Int8Array Intl Iterator " +
    "JSON Map Math NaN Number Object Promise Proxy RangeError ReferenceError " +
    "Reflect RegExp Set String SuppressedError Symbol SyntaxError Temporal TextDecoder TextEncoder " +
    "TypeError URIError URL URLSearchParams Uint16Array Uint32Array Uint8Array Uint8ClampedArray WeakMap WeakRef " +
    "WeakSet atob btoa clearInterval clearTimeout close console crypto decodeURI decodeURIComponent " +
    "encodeURI encodeURIComponent escape eval globalThis isFinite isNaN name onmessage parseFloat " +
    "parseInt performance postMessage queueMicrotask self setInterval setTimeout structuredClone undefined unescape "
  )
    .trim()
    .split(" ");
  const scope = async (wasm: boolean) =>
    run(`
    const i=await create({wasm:${wasm}});
    try {return await i.evaluate("Object.getOwnPropertyNames(globalThis).sort()");} finally {await i.terminate();}
  `);
  expect(await scope(false)).toEqual(names);
  if (await run('return isolator.supports("vm").wasm')) {
    expect(await scope(true)).toEqual([...names, "WebAssembly"].sort());
  }
});

test("the app's objects and prototypes stay in the app", async () => {
  expect(
    await run(`
    const i=await create({wasm:false});
    try {
      const original={n:1}; globalThis.appSentinel=original;
      i.define("local","export function update(o) { Object.prototype.localMarker=1; o.n=2; return [o.n,typeof globalThis.appSentinel,typeof globalThis.WebAssembly]; }");
      const m=await i.import("local");
      return [await m.call("update",original),original.n,Object.prototype.localMarker===undefined,await i.evaluate("Function('return this')()===self")];
    } finally {delete globalThis.appSentinel; await i.terminate();}
  `),
  ).toEqual([[2, "undefined", "undefined"], 1, true, true]);
});

test("the byte budget accounts for copied transfers before detaching", async () => {
  expect(
    await run(`
    const i=await create({});
    const native=__SK_TEST_NATIVE_BUFFER__.alloc(2);
    try {
      await i.evaluate("onmessage=e=>postMessage(Array.from(new Uint8Array(e.data))); 0");
      const b=native.buffer;new Uint8Array(b).set([7,9]);
      const received=new Promise(ok=>i.onmessage=e=>ok(e.data));i.postMessage(b,[b]);
      const values=await received;
      const large = new ArrayBuffer(64*1024*1024,{maxByteLength:64*1024*1024});
      let code;try{i.postMessage(large,[large])}catch(e){code=e.code;}
      return [b.byteLength,values,code,large.byteLength,(await i.exited).reason];
    } finally {native.free();await i.terminate();}
  `),
  ).toEqual([0, [7, 9], "memory", 64 * 1024 * 1024, "memory"]);
});

test("callbacks only cross in top-level positions and live handles have a per-direction limit", async () => {
  expect(
    await run(`
    const i=await create({});
    try {
      i.define("retain", "const kept = []; export function hold(...fs) { kept.push(...fs); return kept.length; } export function make() { return () => 1; }");
      const m = await i.import("retain");
      let nested; try { await m.call("hold", {cb:()=>0}); } catch (e) { nested=e.name; }
      const live = await m.call("hold",...Array.from({length:4096},()=>()=>0));
      let over; try { await m.call("hold",()=>1); } catch (e) { over=e.name; }
      const cb=await m.call("make");await i.terminate();
      let ended;try { await cb(); } catch(e) { ended=e.code; }
      return [nested,live,over,ended];
    } finally { await i.terminate(); }
  `),
  ).toEqual(["DataCloneError", 4096, "RangeError", "terminated"]);
}, 60_000);

test("reload terminates live isolates and rejects pending calls", async () => {
  await run(`
    const i=await create({});globalThis.__SK_TEST_OLD__={i,pending:i.evaluate("new Promise(()=>{})").catch(e=>e.code)};
    return i.state;
  `);
  await app.eval("location.reload(); 'asked'");
  await app.locator("#ready").waitFor();
  expect(
    await run(`
    const {i,pending}=__SK_TEST_OLD__;return [(await i.exited).reason,i.state,await pending,isolator.list().length];
  `),
  ).toEqual(["terminated", "closed", "terminated", 0]);
}, 60_000);

test("messages transfer buffers in both directions and host calls carry callbacks and errors", async () => {
  expect(
    await run(`
    const i=await create({expose:{test:{
      async twice(callback) { return async x => (await callback(x))*2; },
      fail(){throw new TypeError("host failure")}
    }}});
    try {
      i.define("test", "import {twice,fail} from 'host:test'; export async function both(){ const f=await twice(x=>x+1); let err; try {await fail()} catch(e){err=[e.name,e.message,e.stack]} return [await f(5),err]; } export function bad(){throw new RangeError('plugin failure')}");
      const m=await i.import("test");
      const both=await m.call("both");
      let pluginError; try { await m.call("bad") } catch(e) {pluginError=[e.name,e.message,Boolean(e.stack)];}
      const received=new Promise(resolve=>i.onmessage=e=>resolve(Array.from(new Uint8Array(e.data))));
      await i.evaluate("onmessage=e=>{ const a=new Uint8Array(e.data); a[0]++; postMessage(a.buffer,[a.buffer]); }; undefined");
      const b=new Uint8Array([8,2]).buffer; i.postMessage(b,[b]);
      return [both,pluginError,b.byteLength,await received];
    } finally {await i.terminate()}
  `),
  ).toEqual([[12, ["TypeError", "host failure", ""]], ["RangeError", "plugin failure", true], 0, [9, 2]]);
}, 60_000);

test("voluntary closure, task and heap limits, and termination settle pending calls", async () => {
  expect(
    await run(`
    const outcomes=[];
    for(const [options,src,terminate] of [
      [{},"close()",false],[{limits:{taskTime:150}},"while(true){}",false],
      [{limits:{memory:8388608}},"const xs=[];while(true)xs.push(new Array(8192).fill(xs.length))",false],
      [{},"new Promise(()=>{})",true]
    ]) {
      const i=await create(options); const pending=i.evaluate(src).catch(e=>[e instanceof IsolateError,e.code]);
      if(terminate) await i.terminate();
      const exit=await i.exited; outcomes.push([exit.reason,await pending,i.state,(await i.terminate())===exit]);
    }
    const survivor=await create({});try {return [outcomes,await survivor.evaluate("6*7")];}finally{await survivor.terminate();}
  `),
  ).toEqual([
    [...["closed", "timeout", "memory", "terminated"].map((code) => [code, [true, code], "closed", true])],
    42,
  ]);
}, 60_000);
