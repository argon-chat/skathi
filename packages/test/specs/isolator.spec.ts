import { afterAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { rm } from "node:fs/promises";
import { X509Certificate } from "node:crypto";
import { createSecureServer } from "node:http2";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { launch, MACOS, needs, testHost, WAYLAND, WINDOWS } from "../src/index";

const app = await launch({
  app: "packages/test/apps/isolator/src/main.ts",
  label: "isolator",
});
afterAll(() => app.close());

type Level = "vm" | "realm" | "process";
const LEVELS: Level[] = ["vm", "realm", "process"];
const sqlite = (await needs("sqlite")) ? test : test.skip;

async function runAt(level: Level, source: string, timeout = 30_000, host = app): Promise<unknown> {
  await host.eval(`globalThis.__skIsoResult = ""; (async () => {
    const { isolator, Isolate, IsolateModule, IsolateError } = __SK_TEST_ISOLATION__;
    const create = options => isolator.create({level: ${JSON.stringify(level)}, ...options});
    ${source}
  })().then(v => globalThis.__skIsoResult = JSON.stringify({value:v}),
    e => globalThis.__skIsoResult = JSON.stringify({error:String(e), stack:String(e?.stack)})); "started"`);
  const until = Date.now() + timeout;
  while (Date.now() < until) {
    const raw = await host.eval("globalThis.__skIsoResult || ''");
    if (raw) {
      const result = JSON.parse(String(raw)) as {
        error?: string;
        stack?: string;
        value?: unknown;
      };
      if (result.error) throw new Error(result.error + "\n" + result.stack);
      return result.value;
    }
    await Bun.sleep(20);
  }
  throw new Error("The isolate operation did not settle");
}

const run = (source: string, timeout?: number) => runAt("vm", source, timeout);

test("process wakes for idle WebAssembly compilations", async () => {
  if (!(await runAt("process", 'return isolator.supports("process").wasm'))) return;
  const elapsed = await runAt(
    "process",
    `
    const i=await create({});
    try {
      return await i.evaluate(${JSON.stringify(`(async () => {
        const bytes = new Uint8Array([0,97,115,109,1,0,0,0,1,7,1,96,2,127,127,1,127,3,2,1,0,7,7,1,3,97,100,100,0,0,10,9,1,7,0,32,0,32,1,106,11]);
        const start = performance.now();
        for (let k=0; k<3; k++) await WebAssembly.compile(bytes);
        return performance.now() - start;
      })()`)});
    } finally {await i.terminate()}
  `,
  );
  expect(elapsed).toBeLessThan(750);
}, 15000);

test.each(LEVELS)(
  "%s reuses a cache entry as soon as the response body settles",
  async (level) => {
    let hits = 0;
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch: () => new Response("v" + ++hits, { headers: { "cache-control": "max-age=600" } }),
    });
    try {
      expect(
        await runAt(
          level,
          `
      const id="immediate-"+Date.now(),root="http://127.0.0.1:${server.port}/";
      const i=await create({partition:id,net:{fetch:[root+"*"],cache:true}});
      try {
        return await i.evaluate("(async()=>{const f=()=>fetch('"+root+"c').then(r=>r.text());return [await f(),await f()]})()");
      } finally {await i.terminate();await isolator.partition(id).delete()}
    `,
        ),
      ).toEqual(["v1", "v1"]);
      expect(hits).toBe(1);
    } finally {
      server.stop(true);
    }
  },
  15000,
);

test("process isolates catch invalid calls without a JIT", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({});
    try {
      return await i.evaluate("try { ({}).f() } catch (e) { e instanceof TypeError }");
    } finally { await i.terminate(); }
  `,
    ),
  ).toBe(true);
});

const busyTasks = [
  "for (;;) new DOMException()",
  "for (;;) performance.now()",
  'for (;;) new File([], "entry")',
  'for (;;) { try { indexedDB.open("entry") } catch (e) { if (e.name !== "QuotaExceededError") throw e } }',
  "for (;;) {}",
  'for (;;) new URL("http://a/b?c")',
  'for (;;) new URLSearchParams("a=b").toString()',
  'for (;;) new Request("https://example.test/")',
  'for (;;) new Response("a")',
  "const b=new Uint8Array(65536); for (;;) crypto.getRandomValues(b)",
  "for (;;) crypto.randomUUID()",
  'const b=new Uint8Array(32); for (;;) crypto.subtle.digest("SHA-256",b)',
  'for (;;) atob("YWJj")',
  'for (;;) new TextEncoder().encode("a")',
  "for (;;) new Headers()",
  "for (;;) new Blob()",
  "for (;;) structuredClone({a:1})",
  'for (;;) JSON.parse("[]")',
  'for (;;) new Intl.NumberFormat("en")',
  "for (;;) new FormData()",
  "for (;;) clearTimeout(setTimeout(()=>{},5000))",
  'for (;;) fetch("https://outside.test/").catch(()=>{})',
];

for (const mode of ["realm", "vm", "terminate"] as const) {
  const level = mode === "terminate" ? "vm" : mode;
  test(`${mode} releases the partition after interrupting native calls`, async () => {
    const host = await launch({ app: "packages/test/apps/isolator/src/main.ts", label: "isolator-stop-" + mode });
    try {
      for (const task of busyTasks) {
        const timer = setTimeout(() => host.killSync(), 6000);
        try {
          const reason = mode === "terminate" ? "terminated" : "timeout";
          const database = task.includes("indexedDB.open");
          const row = await runAt(
            level,
            `
            const id="interrupt-${mode}", part=isolator.partition(id);
            const i=await create({partition:id,storage:{local:true,${database ? "indexedDB:true" : ""}},net:{fetch:["https://example.test/*"]},limits:{taskTime:${mode === "terminate" ? 5000 : 120}}});
            if (${database}) await i.evaluate('new Promise((resolve,reject)=>{const r=indexedDB.open("entry");r.onsuccess=()=>{globalThis.db=r.result;resolve()};r.onerror=()=>reject(r.error)})');
            const start=performance.now();
            const entered=new Promise(ok=>i.onmessage=ok);
            const pending=i.evaluate(${JSON.stringify("postMessage(1);" + task)}).then(()=>null,e=>e.code);
            if (${mode === "terminate"}) {
              await Promise.race([entered,pending]);
              await new Promise(ok=>setTimeout(ok,40));
              i.terminate();
            }
            const exit=await i.exited;
            await part.delete();
            return [await pending,exit.reason,performance.now()-start<1000,await Promise.resolve(6*7)];
          `,
            4500,
            host,
          );
          expect(row, task).toEqual([reason, reason, true, 42]);
        } catch (cause) {
          throw new Error(`${mode} did not stop ${task}`, { cause });
        } finally {
          clearTimeout(timer);
        }
      }
    } finally {
      await host.close();
    }
  }, 60000);
}

test("only process isolates run WebAssembly loops without host calls", async () => {
  const wasm =
    "new WebAssembly.Instance(new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0,1,4,1,96,0,0,3,2,1,0,7,5,1,1,102,0,0,10,9,1,7,0,3,64,12,0,11,11]))).exports.f()";
  for (const level of LEVELS) {
    const available = await runAt(level, `return isolator.supports("${level}").wasm`);
    if (level !== "process") expect(available).toBe(false);
    if (!available) {
      expect(
        await runAt(
          level,
          `
        const i=await create({});
        try {return [await i.evaluate("typeof WebAssembly"),await create({wasm:true}).then(j=>j.terminate(),e=>e.code)]}
        finally {await i.terminate()}
      `,
        ),
      ).toEqual(["undefined", "unsupported"]);
    } else {
      expect(
        await runAt(
          level,
          `
        const i=await create({limits:{taskTime:150}});
        const pending=i.evaluate(${JSON.stringify(wasm)}).catch(e=>e.code);
        return [await pending,(await i.exited).reason];
      `,
        ),
      ).toEqual(["timeout", "timeout"]);
    }
  }
}, 20000);
function certificate() {
  const cert = readFileSync(join(import.meta.dir, "../fixtures/tls/localhost-cert.pem"), "utf8");
  const key = readFileSync(join(import.meta.dir, "../fixtures/tls/localhost-key.pem"), "utf8");
  const fingerprint = new X509Certificate(cert).fingerprint256;
  const pin = fingerprint.replaceAll(":", "").toLowerCase();
  return { cert, key, fingerprint, pin };
}

test("TLS pins normalize origin spellings for add, list and remove", async () => {
  expect(
    await run(`
    const pins=__SK_TEST_PINS__, fp="ab".repeat(32);
    const rows=[];
    for (const [alias,name] of [["HTTPS://EXAMPLE.TEST:443/","https://example.test"],["https://bücher.test","https://xn--bcher-kva.test"],["wss://[0:0:0:0:0:0:0:1]:443","wss://[::1]"]]){
      try {
        rows.push([pins.add(alias,fp),pins.add(name,fp),pins.list().some(p=>p.origin===name && p.fingerprint===fp),pins.remove(name,fp),pins.remove(alias,fp)]);
      } finally {pins.remove(alias,fp);pins.remove(name,fp)}
    }
    return rows;
  `),
  ).toEqual(Array(3).fill([true, false, true, true, false]));
});

test("TLS pins check the peer before opening HTTP/2 streams for fetch and EventSource", async () => {
  const { cert, key, pin } = certificate();
  const server = createSecureServer({ cert, key, allowHTTP1: false });
  const requests: string[] = [];
  server.on("request", (req, res) => {
    requests.push(req.httpVersion);
    if (req.url === "/events") {
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.end("data: hello\n\n");
    } else res.end("ok");
  });
  await new Promise<void>((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Missing HTTP/2 listener");
  const origin = `https://127.0.0.1:${address.port}`;
  try {
    expect(
      await run(`
      const pins=__SK_TEST_PINS__, a="${origin}", pin="${pin}", wrong="00".repeat(32);
      const read=()=>fetch(a).then(r=>r.text(),e=>e.certificateFingerprint);
      try {
        const rows=[await read()];
        pins.add(a,wrong);rows.push(await read());
        pins.add(a,pin);rows.push(await read());
        rows.push(await new Promise(ok=>{const s=new EventSource(a+"/events");s.onmessage=e=>{s.close();ok(e.data)};s.onerror=()=>{s.close();ok("failed")}}));
        pins.remove(a,pin);pins.remove(a,wrong);rows.push(await read());
        return rows;
      } finally {pins.remove(a,pin);pins.remove(a,wrong)}
    `),
    ).toEqual([pin, pin, "ok", "hello", pin]);
    expect(requests).toEqual(["2.0", "2.0"]);
  } finally {
    server.close();
  }
}, 45000);

test("TLS pins are exact, scoped and checked before any HTTP request", async () => {
  const { cert, key, fingerprint, pin } = certificate();
  let requests = 0;
  let redirect = "";
  const listen = () =>
    Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      tls: { key, cert },
      fetch(req, server) {
        requests++;
        if (server.upgrade(req)) return;
        switch (new URL(req.url).pathname) {
          case "/redirect":
            return Response.redirect(redirect);
          case "/events":
            return new Response("data: hello\n\n", { headers: { "Content-Type": "text/event-stream" } });
          default:
            return new Response("ok", { headers: { "Cache-Control": "max-age=300" } });
        }
      },
      websocket: {
        open(ws) {
          ws.send("hello");
        },
        message() {},
      },
    });
  const a = listen(),
    b = listen();
  const origin = a.url.origin,
    wss = origin.replace("https:", "wss:");
  redirect = b.url.origin;
  const plain = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => Response.redirect(origin + "/destination") });
  const globals = `const a="${origin}", b="${redirect}", ws="${wss}", fp="${fingerprint}", pin="${pin}", wrong="0".repeat(64), pins=globalThis.__SK_TEST_PINS__;
    const read=url=>fetch(url).then(r=>r.text(),e=>[e.certificateFingerprint,e.certificateOrigin]);
    const socket=()=>new Promise(ok=>{const s=new WebSocket(ws);s.onmessage=e=>{s.close();ok(e.data)};s.onerror=e=>ok(e.certificateFingerprint)});`;
  try {
    expect(await run(globals + "return await read(a)")).toEqual([pin, origin]);
    expect(await run(globals + "pins.add(a,wrong);return await read(a)")).toEqual([pin, origin]);
    expect(requests).toBe(0);
    expect(
      await run(
        globals +
          `
      pins.add(a,fp);pins.add(a,pin);
      const event=new Promise(ok=>{const s=new EventSource(a+"/events");s.onmessage=e=>{s.close();ok(e.data)};s.onerror=()=>{s.close();ok("failed")}});
      const rows=[await read(a),await read(a),await read(b),await read(a+"/redirect"),await event,await socket()];
      pins.add(ws,fp);
      rows.push(await socket(),pins.list().filter(p=>p.origin===a).length);
      return rows;
    `,
      ),
    ).toEqual(["ok", "ok", [pin, redirect], [pin, redirect], "hello", pin, "hello", 2]);
    expect(await run(globals + `return read("${plain.url.origin}")`)).toBe("ok");
    for (const level of LEVELS) {
      expect(
        await runAt(
          level,
          globals +
            `
        const fetch=[a+"/*"], rows=[];
        const listen=i=>{
          const events=[];
          let accept;
          const ready=new Promise(ok=>{accept=ok});
          i.onnetwork=e=>{events.push([e.isTrusted && e.kind==="certificate-refused",e.origin,e.fingerprint]);accept()};
          return async result=>{
            if(result==="refused") await Promise.race([ready,new Promise(ok=>setTimeout(ok,1500))]);
            rows.push([result,events]);
          };
        };
        for (const net of [{fetch},{fetch,pins:{[a]:wrong}},{fetch,pins:{[a]:[wrong,fp]}},{fetch,pins:{[a]:pin}}]){
          const i=await create({net});
          try {
            const observe=listen(i);
            await i.evaluate("console.warn('refused leaf certificate SHA-256 ' + '00'.repeat(32));postMessage({type:'network',fingerprint:'00'.repeat(32)})");
            await observe(await i.evaluate("fetch('"+a+"').then(r=>r.text(),e=>'certificateFingerprint' in e?'leaked':'refused')"))}
          finally {await i.terminate()}
        }
        for (const pins of [{},{[ws]:pin}]) {
          const i=await create({net:{websocket:[ws+"/*"],pins}});
          try {await listen(i)(await i.evaluate("new Promise(ok=>{const s=new WebSocket('"+ws+"');s.onmessage=e=>{s.close();ok(e.data)};s.onerror=e=>ok('certificateFingerprint' in e?'leaked':'refused')})"))}
          finally {await i.terminate()}
        }
        rows.push(await create({net:{fetch,pins:{[b]:pin}}}).then(i=>i.terminate(),e=>e.code));
        return rows;
      `,
        ),
      ).toEqual([
        ["refused", [[true, origin, pin]]],
        ["refused", [[true, origin, pin]]],
        ["ok", []],
        ["ok", []],
        ["refused", [[true, wss, pin]]],
        ["hello", []],
        "denied",
      ]);
    }
    const before = requests;
    expect(
      await run(
        globals +
          `
      pins.remove(a,fp);const mismatch=await read(a);
      pins.remove(a,wrong);return [mismatch,await read(a)];
    `,
      ),
    ).toEqual([
      [pin, origin],
      [pin, origin],
    ]);
    expect(requests).toBe(before);
  } finally {
    await run(globals + "if(pins){pins.remove(a,fp);pins.remove(a,wrong);pins.remove(ws,fp)}");
    a.stop(true);
    b.stop(true);
    plain.stop(true);
  }
}, 45000);

function helpers(): number[] {
  const win = process.platform === "win32";
  const result = win
    ? spawnSync(
        "powershell.exe",
        [
          "-NoProfile",
          "-Command",
          `Get-CimInstance Win32_Process -Filter 'ParentProcessId=${app.pid}' | Where-Object CommandLine -Match ' --sk-isolate$' | ForEach-Object ProcessId`,
        ],
        { encoding: "utf8", windowsHide: true },
      )
    : spawnSync("ps", ["-axo", "pid=,ppid=,command="], { windowsHide: true, encoding: "utf8" });
  if (result.status !== 0) throw new Error(result.stderr || "Cannot inspect isolate helpers");
  return result.stdout
    .trim()
    .split(/\r?\n/)
    .flatMap((line) => {
      if (win) return /^\d+$/.test(line.trim()) ? [Number(line.trim())] : [];
      const match = /^\s*(\d+)\s+(\d+)\s+.* --sk-isolate$/.exec(line);
      return match && Number(match[2]) === app.pid ? [Number(match[1])] : [];
    });
}

function inspect(command: string, args: string[]): string {
  const result = spawnSync(command, args, { encoding: "utf8", windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0 || !result.stdout.trim()) {
    throw new Error(`${command} could not inspect the host: ${result.stderr}`);
  }
  return result.stdout.trim();
}

function privateBytes(): number {
  return Number(
    inspect("powershell.exe", ["-NoProfile", "-Command", `(Get-Process -Id ${app.pid}).PrivateMemorySize64`]),
  );
}

function hostResources(): { handles: number; threads: number } {
  const pid = String(app.pid);
  const lines = (text: string) => text.split("\n").length;
  if (process.platform === "win32") {
    const [handles = NaN, threads = NaN] = inspect("powershell.exe", [
      "-NoProfile",
      "-Command",
      `$p=Get-Process -Id ${pid}; "$($p.HandleCount) $($p.Threads.Count)"`,
    ])
      .split(" ")
      .map(Number);
    if (!Number.isInteger(handles) || !Number.isInteger(threads)) throw new Error("Cannot read host handle counts");
    return { handles, threads };
  }
  if (process.platform === "linux") {
    return {
      handles: lines(inspect("ls", [`/proc/${pid}/fd`])),
      threads: lines(inspect("ls", [`/proc/${pid}/task`])),
    };
  }
  return { handles: lines(inspect("lsof", ["-p", pid])), threads: lines(inspect("ps", ["-M", "-p", pid])) };
}

test("process isolate cycles leave no helper, handle, pipe or thread behind", async () => {
  const cycles = (n: number) =>
    runAt(
      "process",
      `const partition="process-cycles";
      try {
        for(let n=0;n<${n};n++){
          const i=await create({
            modules:["skathi:image"],limits:{taskTime:1000},partition,storage:{local:true,session:true,indexedDB:true},
            net:{fetch:["https://example.test/*"],cache:true}
          });
          try {
            await i.evaluate("import('skathi:image').then(async m=>{const d=new m.ImageDecoder({type:'image/x-portable-pixmap',data:new TextEncoder().encode('P3 1 1 255 255 0 0')});(await d.decode()).image.close();d.close()})");
            await i.evaluate("localStorage.probe='saved'; sessionStorage.probe='tmp'; indexedDB.databases().then(d=>d.length)");
          } finally {await i.terminate()}
        }
        return isolator.list().length;
      } finally {await isolator.partition(partition).delete()}`,
      120_000,
    );
  expect(await cycles(10)).toBe(0);
  await Bun.sleep(500);
  const before = hostResources();
  const startBytes = process.platform === "win32" ? privateBytes() : 0;
  expect(await cycles(60)).toBe(0);
  await Bun.sleep(500);
  const after = hostResources();
  if (process.platform === "win32") {
    const growth = privateBytes() - startBytes;
    console.log("process churn private byte delta", growth, before, after);
    expect(growth).toBeLessThan(12 << 20);
  }
  expect(helpers()).toEqual([]);
  expect(after.handles - before.handles).toBeLessThan(32);
  expect(after.threads - before.threads).toBeLessThan(3);
}, 180_000);

test("a helper crash rejects pending calls and the host can start another isolate", async () => {
  const held = await runAt(
    "process",
    `
    globalThis.__crashGuest = await create({name:"exporter", modules:["skathi:power"]});
    const hold = await __crashGuest.evaluate("import('skathi:power').then(({power})=>power.keepAwake({level:'display',reason:'Plugin export'}).then(h=>h.reason,e=>e.name))");
    globalThis.__crashCall = __crashGuest.evaluate("new Promise(()=>{})").catch(e=>[e instanceof IsolateError,e.code]);
    return hold;
  `,
  );
  try {
    const holds = async () => ((await app.send("power")) as { holds: unknown[] }).holds;
    const host = await testHost();
    if (host.edition !== "desktop" && !host.stdModules.has("power")) {
      expect(held).toBe("NotSupportedError");
      expect(await holds()).toEqual([]);
    } else {
      expect(held).toBe("Plugin export");
      expect(await holds()).toContainEqual(
        expect.objectContaining({
          owner: "isolate:exporter",
          reason: held,
          level: "display",
          ...(process.env.SK_TEST_SWAY === "1" ? { backend: "wayland" } : {}),
        }),
      );
    }
    const children = helpers();
    expect(children).toHaveLength(1);
    const [pid] = children;
    if (pid === undefined) throw new Error("Missing helper process");
    process.kill(pid, "SIGKILL");
    expect(
      await runAt(
        "process",
        `
      const {reason,exitCode} = await __crashGuest.exited;
      const next = await create({});
      try { return [reason, Number.isInteger(exitCode), await __crashCall, await next.evaluate("42")]; }
      finally { await next.terminate(); }
    `,
      ),
    ).toEqual(["crashed", true, [true, "crashed"], 42]);
    expect(await holds()).toEqual([]);
  } finally {
    await run("await __crashGuest.terminate(); delete globalThis.__crashGuest; delete globalThis.__crashCall;");
  }
}, 60_000);

test("process clones reject unsupported values before detaching transferred buffers", async () => {
  expect(
    await runAt(
      "process",
      `
    const i = await create({});
    try {
      const result = await i.evaluate("const b=new ArrayBuffer(16); let failed; try {postMessage([b,/x/],[b])} catch(e) {failed=e.name} [failed,b.byteLength]");
      const err = await i.evaluate("new ArrayBuffer(2,{maxByteLength:32})").catch(e=>e.name);
      return [...result, err, (await i.memory()).process > 0];
    } finally { await i.terminate(); }
  `,
    ),
  ).toEqual(["DataCloneError", 16, "DataCloneError", true]);
});

test("the app delivers a queued process result before voluntary close", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({});
    try {
      const value=i.evaluate("setTimeout(close,20);42");
      const until=performance.now()+150;
      while(performance.now()<until){}
      return [await value,(await i.exited).reason];
    } finally {await i.terminate();}
  `,
    ),
  ).toEqual([42, "closed"]);
});

test("terminating a process isolate stops its events before the helper exit is confirmed", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({});
    let ended=false,late=0,seen=0;
    i.onmessage=()=>{seen++;if(ended)late++;};
    try {
      await i.evaluate("setInterval(()=>{for(let n=0;n<50;n++)postMessage(n)},1);0");
      while(seen<200) await new Promise(r=>setTimeout(r,5));
      const busy=performance.now()+50;
      while(performance.now()<busy){}
      ended=true;
      const exit=await i.terminate();
      await new Promise(r=>setTimeout(r,50));
      return [exit.reason,late];
    } finally {await i.terminate();}
  `,
    ),
  ).toEqual(["terminated", 0]);
});

test("queued process calls behind long tasks start within task time of the helper going idle", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({limits:{taskTime:400}});
    try {
      i.define("work","export function burn(){const t=performance.now()+150;while(performance.now()<t){} return 1}");
      const m=await i.import("work");
      const results=await Promise.all(Array.from({length:8},()=>m.call("burn")));
      return [results.length,i.state];
    } finally {await i.terminate();}
  `,
    ),
  ).toEqual([8, "running"]);
});

test("an idle process call can await several task-time intervals", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({limits:{taskTime:120}});
    try{return await i.evaluate("new Promise(r=>setTimeout(()=>r(42),500))");}
    finally{await i.terminate();}
  `,
    ),
  ).toBe(42);
});

test("bounded process export lists keep the app timer responsive", async () => {
  expect(
    await runAt(
      "process",
      `
    const i=await create({});
    const source=Array.from({length:4096},(_,n)=>"export const e"+n+"=1;").join("");
    try{
      i.define("full",source);
      i.define("over",source+"export const z=1;");
      let prev=performance.now(),lag=0;
      const clock=setInterval(()=>{const now=performance.now();lag=Math.max(lag,now-prev);prev=now;},5);
      try{
        const m=await i.import("full");
        await new Promise(r=>setTimeout(r,10));
        const code=await i.import("over").then(()=>null,e=>e.code);
        return [m.exports.length,code,lag<300];
      }finally{clearInterval(clock);}
    }finally{await i.terminate();}
  `,
    ),
  ).toEqual([4096, "module", true]);
});

test("the app can terminate a busy process and reuse the eighth helper slot", async () => {
  expect(
    await runAt(
      "process",
      `
    const live=[];
    try {
      for (let n=0;n<8;n++) live.push(await create({}));
      const refused=await create({}).then(()=>null,e=>[e.code,e.message.includes("8 active")]);
      const i=live[0], started=new Promise(resolve=>i.onmessage=resolve);
      const call=i.evaluate("postMessage(1); while(true){}").catch(e=>e.code);
      await started;
      const exit=await i.terminate();
      live.push(await create({}));
      return [refused,exit.reason,await call,await live[8].evaluate("42")];
    } finally {await Promise.all(live.map(i=>i.terminate()));}
  `,
    ),
  ).toEqual([["unsupported", true], "terminated", "terminated", 42]);
}, 60_000);

test("repeated process creation releases helpers and measures isolate calls", async () => {
  for (const level of LEVELS) {
    const samples = await runAt(
      level,
      `
      const starts=[], calls=[];
      for (let n=0; n<50; n++) {
        const start=performance.now(), i=await create({});
        try {
          starts.push(performance.now()-start);
          i.define("bench","export const echo=x=>x"); const m=await i.import("bench");
          const begin=performance.now();
          if(await m.call("echo",0)!==0) throw Error("Unexpected call result");
          calls.push(performance.now()-begin);
          const replies=await Promise.all(Array.from({length:19},(_,k)=>m.call("echo",k+1)));
          if(replies.some((v,k)=>v!==k+1)) throw Error("Unexpected call result");
        } finally { await i.terminate(); }
      }
      const median=values=>values.sort((a,b)=>a-b)[Math.floor(values.length/2)];
      return {startMs:median(starts),roundTripMs:median(calls),live:isolator.list().length};
    `,
      300_000,
    );
    expect(samples).toMatchObject({ live: 0 });
    console.log("Isolate timings", level, samples);
  }
  expect(helpers()).toEqual([]);
}, 650_000);

test.each(LEVELS)(
  "%s delivers a message burst with and without a timer",
  async (level) => {
    expect(
      await runAt(
        level,
        `
    const rows=[];
    for(const limits of [undefined,{taskTime:2000}]){
      const i=await create({limits});
      try{
        await i.evaluate("globalThis.n=0;onmessage=()=>{n++};0");
        for(let k=0;k<3000;k++) i.postMessage(k);
        rows.push(await i.evaluate("n"));
      }finally{await i.terminate()}
    }
    return rows;
  `,
      ),
    ).toEqual([3000, 3000]);
  },
  30000,
);

test.each(LEVELS)(
  "%s preserves exit details with disk grants",
  async (level) => {
    expect(
      await runAt(
        level,
        `
    const rows=[];
    for(const grants of [{storage:{local:true}},{net:{cache:true,fetch:["https://example.test/*"]}}]){
      for(const [code,limits,src] of [["timeout",{taskTime:150},"while(true){}"],["memory",{memory:192<<20},"const xs=[];while(true)xs.push(new Array(8192).fill(xs.length))"]]){
        if(code==="memory" && "${level}"==="realm")continue;
        const i=await create({name:"disk",partition:"exit-test",limits,...grants});
        const e=await i.evaluate(src).catch(e=>e);
        rows.push([e instanceof IsolateError,e.isolateId===i.id,e.isolateName===i.name,e.code,(await i.exited).reason]);
      }
    }
    return rows;
  `,
      ),
    ).toEqual(
      Array.from({ length: 2 }, () =>
        (level === "realm" ? ["timeout"] : ["timeout", "memory"]).map((code) => [true, true, true, code, code]),
      ).flat(),
    );
  },
  40000,
);

test.each(LEVELS)(
  "%s reclaims dropped responses and rejects only a body that is read whole and does not fit",
  async (level) => {
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(req) {
        return new Response(new Uint8Array(Number(new URL(req.url).pathname.slice(1)) << 20));
      },
    });
    try {
      const origin = "http://127.0.0.1:" + server.port;
      const source = `(async()=>{
      for(const [size,count] of [[2,60],[20,20],[40,2]]){
        for(const mode of size===2?["status"]:["arrayBuffer","text","cancel"]){
          for(let k=0;k<count;k++){
            const r=await fetch("${origin}/"+size);
            if(r.status!==200)return false;
            if(mode==="cancel")await r.body.cancel();
            else if(mode!=="status")await r[mode]();
          }
        }
      }
      const e=await fetch("${origin}/70").then(r=>r.arrayBuffer()).catch(e=>e);
      let n=0;
      for await(const chunk of (await fetch("${origin}/200")).body)n+=chunk.length;
      return [e.name,n>>20,(await fetch("${origin}/1")).status];
    })()`;
      expect(
        await runAt(
          level,
          `
      const i=await create({net:{fetch:["${origin}/*"]}});
      try{return await i.evaluate(${JSON.stringify(source)})}finally{await i.terminate()}
    `,
          90000,
        ),
      ).toEqual(["QuotaExceededError", 200, 200]);
    } finally {
      server.stop(true);
    }
  },
  100000,
);

test.each(LEVELS)(
  "%s checks the matching path grant on each hop",
  async (level) => {
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(req) {
        return new URL(req.url).pathname.endsWith("redirect")
          ? Response.redirect(new URL("/a/x%2Fy", req.url))
          : new Response("ok");
      },
    });
    try {
      const origin = "http://127.0.0.1:" + server.port;
      expect(
        await runAt(
          level,
          `
      const rows=[];
      for(const path of ["/*","/a/*"]){
        const i=await create({net:{fetch:["${origin}"+path]}});
        try{
          for(const suffix of ["x%2fy","x%5Cy","x%2Ey","x%252Fy","x%252ey","redirect"])
            rows.push(await i.evaluate("fetch('${origin}/a/"+suffix+"').then(r=>r.status,()=>0)"));
        }finally{await i.terminate()}
      }
      return rows;
    `,
        ),
      ).toEqual([...Array(6).fill(200), ...Array(6).fill(0)]);
    } finally {
      server.stop(true);
    }
  },
  30000,
);

test.each(LEVELS)(
  "%s decodes large JPEG thumbnails and encodes a full HD image",
  async (level) => {
    expect(
      await runAt(
        level,
        `
    const rows=[];
    for(const [w,h] of [[4096,4096],[1920,1080]]){
      const d=new __SK_TEST_IMAGE__({data:new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg" width="'+w+'" height="'+h+'"><rect width="100%" height="100%" fill="red"/></svg>'),type:"image/svg+xml"});
      const {image}=await d.decode();
      const jpeg=await __SK_TEST_ENCODER__.encode(image,{type:"image/jpeg"});
      image.close();d.close();
      const i=await create({modules:["skathi:image"],expose:{app:{jpeg:()=>jpeg}}});
      try{
        i.define("test","import {ImageDecoder, ImageEncoder} from 'skathi:image'; import {jpeg} from 'host:app'; export async function go(small){const d=new ImageDecoder({type:'image/jpeg',data:await jpeg()});const {image}=await d.decode(small?{maxSide:300}:{});return [image.width,image.height,image.pixels[0]>200,small||(await ImageEncoder.encode(image,{type:'image/jpeg'})).byteLength>0]}");
        rows.push(await (await i.import("test")).call("go",w===4096));
      }finally{await i.terminate()}
    }
    return rows;
  `,
        60000,
      ),
    ).toEqual([
      [300, 300, true, true],
      [1920, 1080, true, true],
    ]);
  },
  70000,
);

test.each(LEVELS)(
  "%s reports the slot cap as unsupported",
  async (level) => {
    expect(
      await runAt(
        level,
        `
    const live=[];
    try{
      while(live.length<300)live.push(await create({}));
    }catch(e){return [e instanceof IsolateError,e.code]}
    finally{await Promise.all(live.map(i=>i.terminate()))}
  `,
        30000,
      ),
    ).toEqual([true, "unsupported"]);
  },
  40000,
);

test.each(LEVELS)(
  "%s reports denied DNS answers only on the app handle",
  async (level) => {
    const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response("ok") });
    try {
      expect(
        await runAt(
          level,
          `
      const port=${server.port}, name="http://localhost:"+port+"/", pattern="http://*:"+port+"/*";
      const i=await create({net:{fetch:[pattern]}});
      const reports=[];
      i.onnetwork=e=>reports.push([e.isTrusted,e.host,e.address,e.port]);
      try {
        const denied=await i.evaluate("postMessage({type:'network',address:'192.0.2.1'});fetch('"+name+"').then(()=>false,e=>e instanceof TypeError && !('address' in e) && !/127\\\\.0|::1/.test(String(e)))");
        for(let n=0;n<100 && !reports.length;n++)await new Promise(r=>setTimeout(r,10));
        if(!denied || !reports.length || !reports.every(([trusted,h,a,p])=>trusted && h==='localhost' && (a==='127.0.0.1'||a==='::1') && p===port))return [denied,reports];
      } finally {await i.terminate()}
      const j=await create({net:{fetch:[pattern,"http://127.0.0.1:"+port+"/*"]}});
      const skipped=[];
      j.onnetwork=e=>skipped.push(e.kind);
      try{
        const body=await j.evaluate("fetch('"+name+"').then(r=>r.text())");
        await j.evaluate("0");
        return [body,skipped];
      }finally{await j.terminate()}
    `,
        ),
      ).toEqual(["ok", []]);
    } finally {
      server.stop(true);
    }
  },
  30000,
);

test("process postMessage rejects a burst before exhausting the helper", async () => {
  expect(
    await runAt(
      "process",
      `
    const rows=[];
    for(const limits of [undefined,{taskTime:5000}]){
      const i=await create({limits});
      try{
        await i.evaluate("globalThis.count=0;onmessage=()=>{if(!count){const t=performance.now()+800;while(performance.now()<t){}}count++};0");
        const block=new ArrayBuffer(4<<20);
        let sent=0,failed=false;
        try{for(;sent<24;sent++)i.postMessage(block)}catch(e){failed=e instanceof IsolateError && e.code==="busy"}
        let retained=false;
        try{i.postMessage(block,[block])}catch(e){retained=e.code==="busy" && block.byteLength===(4<<20)}
        const count=await i.evaluate("count");
        rows.push(failed && retained && sent>0 && count===sent && i.state==="running");
      }finally{await i.terminate()}
    }
    return rows;
  `,
    ),
  ).toEqual([true, true]);
}, 30000);

test("realm response pressure keeps frames moving", async () => {
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response(new Uint8Array(2 << 20)) });
  try {
    const source = `(async()=>{
      globalThis.held=new Blob([new Uint8Array(63<<20)]);
      let denied=0;
      for(let j=0;j<20;j++){
        await fetch("http://127.0.0.1:${server.port}/").then(r=>r.text()).catch(e=>{if(e.name==="QuotaExceededError")denied++});
        await new Promise(r=>setTimeout(r,30));
      }
      return denied;
    })()`;
    expect(
      await runAt(
        "realm",
        `
      const i=await create({net:{fetch:["http://127.0.0.1:${server.port}/*"]}});
      let count=0,running=true;
      function frame(){if(running){count++;requestAnimationFrame(frame)}}
      try{requestAnimationFrame(frame);return [await i.evaluate(${JSON.stringify(source)}),count>5]}
      finally{running=false;await i.terminate()}
    `,
      ),
    ).toEqual([20, true]);
  } finally {
    server.stop(true);
  }
}, 30000);

async function measureReplies(slowFrame: boolean) {
  const foreground = MACOS && slowFrame && process.env.GITHUB_ACTIONS === "true";
  let host: typeof app | undefined;
  try {
    host = await launch({
      app: "packages/test/apps/isolator/src/main.ts",
      label: "isolator-waves",
      env: { SK_WINDOW_FOCUS: foreground ? "normal" : "never" },
      window: [160, 100],
    });
    if (MACOS && (!slowFrame || foreground)) {
      const deadline = Date.now() + 5000;
      for (;;) {
        const { windows } = await host.send("windows", { native: true });
        const state = windows[0]?.native;
        if (state?.is_visible && !state.is_miniaturized && state.occlusion_state_visible === foreground) break;
        if (Date.now() > deadline) throw new Error("unexpected sample occlusion: " + JSON.stringify(state));
      }
    }
    const results = await runAt(
      "vm",
      `
      const live=await Promise.all(["vm","realm","process"].map(level=>create({level})));
      const times=[],visibleFrames=[],hiddenMs=[],jobs=[],maxFrames=[0,0,0];
      const cadence=()=>{
        const deltas=times.slice(1).map((t,j)=>t-times[j]).sort((a,b)=>a-b);
        return {intervals:deltas.length,median:deltas[Math.floor(deltas.length/2)],p95:deltas[Math.floor(deltas.length*.95)]};
      };
      let active=true,idle;
      function frame(t){
        if(!active)return;
        times.push(t);
        const ready=document.getElementById("ready");
        const budget=${slowFrame ? 1000 / 60 : 0};
        const start=performance.now();
        let phase=t/200;
        while(performance.now()-start<budget) phase+=0.00001;
        ready.style.opacity=String(0.7+Math.sin(phase)*0.25);
        requestAnimationFrame(frame);
      }
      try {
        requestAnimationFrame(frame);
        // Let the first opacity change reach the renderer before measuring steady-state cadence.
        await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
        for(const hidden of [false,true]){
          if(hidden){active=false;__SK_WINDOW__.appWindow.hide();await new Promise(r=>setTimeout(r,400))}
          for(let index=0;index<live.length;index++){
            const start=performance.now(),n=times.length;
            for(let k=0;k<40;k++){
              const before=times.length;
              await live[index].evaluate("1");
              if(!hidden)maxFrames[index]=Math.max(maxFrames[index],times.length-before);
            }
            if(hidden)hiddenMs.push(performance.now()-start);
            else visibleFrames.push(times.length-n);
          }
          if(!hidden){
            // The jobs are measured on a machine that draws steadily without them.
            const deadline=performance.now()+10000;
            do {
              times.length=0;
              const idleStart=performance.now();
              while(performance.now()-idleStart<1000)await new Promise(r=>requestAnimationFrame(r));
              idle=cadence();
            } while(idle.p95>=100&&performance.now()<deadline);
            times.length=0;
            const start=performance.now();
            while(jobs.length<1000){
              await new Promise(r=>requestAnimationFrame(r));
              const target=Math.min(1000,Math.floor(performance.now()-start));
              while(jobs.length<target)jobs.push(live[0].evaluate("1"));
            }
            await Promise.all(jobs);
          }
        }
        return {visibleFrames,maxFrames,hiddenMs,jobs:jobs.length,idle,...cadence()};
      }finally{active=false;await Promise.all(live.map(i=>i.terminate()))}
    `,
      45000,
      host,
    );
    const sample = results as {
      visibleFrames: number[];
      maxFrames: number[];
      hiddenMs: number[];
      jobs: number;
      idle: { intervals: number; median: number; p95: number };
      median: number;
      intervals: number;
      p95: number;
    };
    const { processReplies, processReplyFrames, maxProcessReplyFrames } = (await host.send("perf")) as {
      processReplies: number;
      processReplyFrames: number;
      maxProcessReplyFrames: number;
    };
    return { ...sample, processReplies, processReplyFrames, maxProcessReplyFrames };
  } finally {
    await host?.close();
  }
}

test("isolate replies run between frames and in a hidden window", async () => {
  // The quiet sample opens underneath the fixture. The second sample spends a refresh in each rAF.
  const samples = [];
  if (MACOS) {
    try {
      await app.eval("__SK_WINDOW__.appWindow.alwaysOnTop = true");
      samples.push(await measureReplies(false));
      await app.eval("__SK_WINDOW__.appWindow.hide(), true");
      const deadline = Date.now() + 5000;
      while (await app.eval("__SK_WINDOW__.appWindow.isVisible()")) {
        if (Date.now() > deadline) throw new Error("fixture still visible");
      }
      samples.push(await measureReplies(true));
    } finally {
      await app.eval("__SK_WINDOW__.appWindow.alwaysOnTop = false; __SK_WINDOW__.appWindow.show(), true");
    }
  } else {
    samples.push(await measureReplies(false));
    if (WAYLAND || WINDOWS) samples.push(await measureReplies(true));
  }
  for (const sample of samples) {
    const detail = JSON.stringify(sample);
    expect(sample.maxFrames).toHaveLength(3);
    // The process crosses a pipe in both directions. Count frames only once its reply is queued.
    expect(sample.processReplies, detail).toBe(80);
    expect(sample.maxProcessReplyFrames, detail).toBeLessThanOrEqual(1);
    expect(sample.processReplyFrames, detail).toBeLessThan(30);
    expect(sample.visibleFrames).toHaveLength(3);
    expect(sample.hiddenMs).toHaveLength(3);
    for (const index of [0, 1]) {
      expect(sample.maxFrames[index], detail).toBeLessThanOrEqual(1);
      expect(sample.visibleFrames[index], detail).toBeLessThan(30);
    }
    for (const ms of sample.hiddenMs) expect(ms, detail).toBeLessThan(1800);
    expect(sample.jobs, detail).toBe(1000);
    expect(sample.idle.intervals, detail).toBeGreaterThan(10);
    expect(sample.idle.p95, detail).toBeLessThan(100);
    expect(sample.intervals, detail).toBeGreaterThan(10);
    expect(sample.p95, detail).toBeLessThan(100);
  }
}, 60000);

const imagePlugin = `
import {Image, ImageDecoder, ImageEncoder} from "skathi:image";
export async function pixels(){
  const raw=new ArrayBuffer(4);
  new Uint8Array(raw).set([7,3,1,255]);
  const source=Image.wrap(raw,{width:1,height:1});
  const dst=new Image(1,1);
  dst.blit(source,{sx:0,sy:0,sw:1,sh:1,dx:0,dy:0});
  const big=await dst.resize(2,1,{filter:"nearest"});
  const tile=await big.crop(1,0,1,1);
  const buffer=tile.toNativeBuffer();
  const result=[raw.byteLength,...new Uint8Array(buffer.buffer),tile.width];
  buffer.free();big.close();dst.close();source.close();
  return [...result,buffer.freed,await outcome(Promise.resolve().then(()=>new Image(4097,1)))];
}
function svg(width,height,body="") {
  return new ImageDecoder({type:"image/svg+xml", data:new TextEncoder().encode(
    '<svg xmlns="http://www.w3.org/2000/svg" width="'+width+'" height="'+height+'">'+body+'</svg>')});
}
async function outcome(job) {
  try { const r=await job; r.image?.close(); return "ok"; } catch(e) {return e.name;}
}
export async function limits(){
  const tooWide = svg(5000,1);
  const large = svg(4096,4096);
  const image = (await svg(2048,2048).decode()).image;
  try {
    const results=[await outcome(tooWide.decode({maxSide:2})),await outcome(large.decode()),
      await outcome(image.resize(16,16)),await outcome(ImageEncoder.encode(image,{type:"image/png"}))];
    const small=(await svg(8,8,'<rect width="8" height="8" fill="red"/>').decode()).image;
    const scaled=await small.resize(4,4);
    const png=await ImageEncoder.encode(scaled,{type:"image/png"});
    const decoded=await new ImageDecoder({type:"image/png",data:png}).decode();
    results.push(decoded.image.width,decoded.image.pixels[0],image.pixels.length>0);
    return results;
  } finally {image.close()}
}
export async function references(hrefs) {
  const values=[];
  for(const href of hrefs) {
    const {image}=await svg(1,1,'<image width="1" height="1" href="'+href+'"/>').decode();
    values.push(image.pixels[3]); image.close();
  }
  return values;
}
export async function jobs(){
  const decoder=svg(8,8);
  const results=await Promise.all(Array.from({length:10},()=>outcome(decoder.decode())));
  return [results.includes("ok"),results.includes("QuotaExceededError"),await outcome(decoder.decode())];
}
export function queue(){
  const decoder=svg(1024,1024,'<rect width="1024" height="1024" fill="red"/>');
  for(let n=0;n<4;n++) void outcome(decoder.decode());
  return true;
}
`;

for (const level of LEVELS) {
  test(`${level} image dimensions, native memory and job limits reject individual calls`, async () => {
    expect(
      await runAt(
        level,
        `
      const i=await create({modules:["skathi:image"]});
      try{
        i.define("images",${JSON.stringify(imagePlugin)});
        const m=await i.import("images");
        return [await m.call("limits"),await m.call("jobs"),await m.call("pixels")];
      }finally{await i.terminate()}
    `,
      ),
    ).toEqual([
      ["RangeError", "QuotaExceededError", "ok", "ok", 4, 255, true],
      [true, true, "ok"],
      [0, 7, 3, 1, 255, 0, true, "RangeError"],
    ]);
  });

  test(`${level} image references use only the isolate's file grants and embedded data`, async () => {
    const root = String(await app.eval("__SK_TEST_FILES__.dirs.data"));
    const path = join(root, "image-ref.png");
    const other = join(root, "image-other.png");
    const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    mkdirSync(root, { recursive: true });
    try {
      for (const file of [path, other]) writeFileSync(file, Buffer.from(png, "base64"));
      const hrefs = [path, other, "data:image/png;base64," + png];
      expect(
        await runAt(
          level,
          `
        const results=[];
        for(const fs of [undefined,{read:[${JSON.stringify(path)}]}]){
          const i=await create({modules:["skathi:image"],fs});
          try{
            i.define("images",${JSON.stringify(imagePlugin)});
            results.push(await (await i.import("images")).call("references",${JSON.stringify(hrefs)}));
          }finally{await i.terminate()}
        }
        return results;
      `,
        ),
      ).toEqual([
        [0, 0, 255],
        [255, 0, 255],
      ]);
    } finally {
      for (const file of [path, other]) rmSync(file, { force: true });
    }
  });

  test(`${level} queued image work can be terminated while app images keep decoding`, async () => {
    expect(
      await runAt(
        level,
        `
      const decoder=new __SK_TEST_IMAGE__({type:"image/svg+xml",data:new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>')});
      const all=[];
      try{
        for(let n=0;n<3;n++) {
          const i=await create({modules:["skathi:image"]});all.push(i);
          i.define("images",${JSON.stringify(imagePlugin)});
        }
        const mods=await Promise.all(all.map(i=>i.import("images")));
        await Promise.all(mods.map(m=>m.call("queue")));
        const first=await decoder.decode();
        await Promise.all(all.map(i=>i.terminate()));
        return [first.image.width,(await decoder.decode()).image.width,isolator.list().length];
      } finally {await Promise.all(all.map(i=>i.terminate())); decoder.close()}
    `,
      ),
    ).toEqual([2, 2, 0]);
  });
}

test("reports the available level and rejects unavailable grants before creation", async () => {
  expect(
    await run(`
    const codes=[];
    for (const options of [{level:"realm",limits:{memory:1<<24}},{jit:false},{modules:["skathi:fs"]},{modules:["skathi:network"]},{modules:["skathi:process"]},{net:{tcp:["*:80"]}}]) {
      try { await create(options); } catch(e) { codes.push([e instanceof IsolateError, e.code]); }
    }
    const realm=isolator.supports("realm");
    return [isolator.supports("vm").memoryLimit,isolator.supports("vm").available,
      realm.available,realm.memoryLimit,realm.taskTime,isolator.supports("process").available,codes,isolator.list().length];
  `),
  ).toEqual([
    "soft",
    true,
    true,
    "none",
    true,
    true,
    [...Array.from({ length: 2 }, () => [true, "unsupported"]), ...Array.from({ length: 4 }, () => [true, "denied"])],
    0,
  ]);
});

test.each(LEVELS)("%s delegates an explicit app-owned file under an empty manifest filesystem grant", async (level) => {
  expect(
    await runAt(
      level,
      `
    const {dirs,fs} = __SK_TEST_FILES__;
    const path = dirs.data + "/isolate-" + Date.now();
    const own = dirs.config + "/other";
    let outside;
    try { await create({fs:{read:[dirs.home]}}); } catch (e) { outside=e.code; }
    const i=await create({modules:["skathi:fs"],fs:{read:[path],write:[path]}});
    try {
      i.define("files", "import * as mod from 'skathi:fs'; export async function check(path,own) { const fs=mod.fs; await fs.write(path,'delegated'); let denied; try { await fs.exists(own); } catch(e) { denied=e.code; } return [Object.keys(mod), await fs.readText(path), denied]; }");
      return [outside, await (await i.import("files")).call("check",path,own), await fs.readText(path)];
    } finally { await i.terminate(); await fs.remove(path,{missingOk:true}); }
  `,
    ),
  ).toEqual(["denied", [["fs"], "delegated", "EFORBIDDEN"], "delegated"]);
});

test.each(LEVELS)(
  "%s applies fetch grants to redirects and DNS and keeps caches, connections and cookies private",
  async (level) => {
    let hits = 0;
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request, server) {
        const path = new URL(request.url).pathname;
        if (path === "/ok/redirect") return Response.redirect(new URL("/other", request.url));
        hits++;
        return Response.json([hits, request.headers.get("cookie"), server.requestIP(request)?.port], {
          headers: {
            "cache-control": "max-age=600",
            "set-cookie": "scope=host; Path=/",
          },
        });
      },
    });
    try {
      const result = await runAt(
        level,
        `
      const origin="http://127.0.0.1:${server.port}", url=origin+"/ok/body";
      const host=await (await fetch(url,{credentials:"include"})).json();
      const i=await create({net:{fetch:[origin+"/ok/*","http://*:${server.port}/by-name"]}});
      try {
        i.define("requests", "export async function go(url,denied){const rows=[]; for(let n=0;n<2;n++) rows.push(await (await fetch(url,{credentials:'include',headers:{Cookie:'scope=explicit'}})).json()); const errors=[]; for(const path of denied) { try { await fetch(path); errors.push(false); } catch(e){ errors.push(e instanceof TypeError); } } return [rows,errors];}");
        const [rows,errors]=await (await i.import("requests")).call("go",url,[origin+"/ok/redirect","http://localhost:${server.port}/by-name",origin+"/ok/%2F","/relative","file:///local","blob:missing"]);
        return [rows.map(r=>r.slice(0,2)),rows.every(r=>r[2]!==host[2]),errors];
      } finally { await i.terminate(); }
    `,
      );
      expect(result).toEqual([
        [
          [2, null],
          [3, null],
        ],
        true,
        [true, true, true, true, true, true],
      ]);
      expect(hits).toBe(3);
    } finally {
      server.stop(true);
    }
  },
);

test.each(LEVELS)(
  "%s shares only the selected partition with the app and follows grants on every hop",
  async (level) => {
    let deniedHits = 0;
    const handshakes: (string | null)[] = [];
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request, server) {
        const path = new URL(request.url).pathname;
        if (path === "/socket") {
          handshakes.push(request.headers.get("cookie"));
          if (server.upgrade(request, { headers: { "set-cookie": "socket=ok; Path=/" } })) return;
        }
        if (path === "/app") return new Response(null, { headers: { "set-cookie": "appOnly=secret; Path=/" } });
        if (path === "/ok/login") {
          return new Response(null, {
            status: 302,
            headers: { location: "/ok/me", "set-cookie": "sid=signed; HttpOnly; Max-Age=600; Path=/" },
          });
        }
        if (path === "/ok/escape") return Response.redirect(new URL("/denied", request.url));
        if (path === "/denied") deniedHits++;
        return Response.json([request.headers.get("cookie"), request.headers.get("cookie2")], {
          headers: { "set-cookie": path === "/ok/me" ? "private=1; Path=/hidden" : "ignored=1; Path=/" },
        });
      },
      websocket: { message() {} },
    });
    try {
      const result = await runAt(
        level,
        `
        const origin="http://127.0.0.1:${server.port}", url=origin+"/ok/me", ws="ws://127.0.0.1:${server.port}/socket";
        const net={fetch:[origin+"/ok/*"], websocket:[ws], cookies:"own"};
        const id="cookie-${level}", options={net,partition:id};
        await fetch(origin+"/app",{credentials:"include"});
        const part=isolator.partition(id), jar=part.cookies;
        await part.clear();
        const rows=[];
        const request=(i,path="/ok/me",credentials)=>i.evaluate("fetch("+JSON.stringify(origin+path)+","+JSON.stringify({credentials,headers:{Cookie:'forged=1',Cookie2:'forged=2'}})+").then(async r=>[...await r.json(),r.headers.get('set-cookie'),r.headers.getSetCookie().length])");
        for (const bad of [{net:{cookies:"own"}},{net:{cookies:"own",fetch:[]}},{net:{cookies:"bad"}},{partition:""},{net,partition:"../bad"}]) {
          try { const i=await create(bad);await i.terminate();rows.push(false); } catch(e) { rows.push(e.code); }
        }
        let i=await create(options);
        try {
          rows.push(await i.evaluate("typeof partition"));
          rows.push(await request(i,"/ok/login"));
          const none=await create({partition:id,net:{fetch:net.fetch}});
          try { rows.push(await request(none,"/ok/me","include")); } finally { await none.terminate(); }
          rows.push(await request(i,"/ok/ignore","omit"));
          rows.push(await request(i,"/ok/escape").catch(()=> "denied"));
          rows.push(jar.get(url,"sid").httpOnly,jar.getAll(url).map(c=>c.name));
          await i.evaluate("new Promise((resolve,reject)=>{const s=new WebSocket("+JSON.stringify(ws)+");s.onopen=()=>{s.close();resolve(true)};s.onerror=()=>reject(Error('handshake'))})");
          rows.push(jar.get(url,"socket").value,jar.delete(url,"socket"));
          const sibling=await create({...options,level:"${level === "process" ? "vm" : "process"}"});
          try { rows.push(await request(sibling)); } finally { await sibling.terminate(); }
          const same=await create(options);
          try {
            rows.push(await request(same));
            const other=await create({...options,partition:id+"-other"});
            try { rows.push(await request(other)); } finally { await other.terminate(); }
            await part.clear(["cookies"]);
            rows.push(await request(same),await request(i));
          } finally { await same.terminate(); }
          await request(i,"/ok/login");
          const fresh=await create({net});
          try { rows.push(await request(fresh)); } finally { await fresh.terminate(); }
          rows.push(isolator.partition(id+"-other").cookies.get(url,"sid"));
          const appCookies=(await (await fetch(url,{credentials:"include"})).json())[0];
          rows.push(appCookies.includes("appOnly=secret"),appCookies.includes("sid=signed"));
          await i.terminate();
          rows.push(jar.get(url,"sid").value);
          jar.set({url,name:"offline",value:"ready",path:"/"});
          i=await create(options);
          rows.push(await request(i,"/ok/me","include"));
          jar.delete(url,"offline");
          jar.set({url,name:"seed",value:"yes",httpOnly:true});
          rows.push(await request(i));
          jar.clear();
          rows.push(await request(i));
        } finally { await i.terminate(); await part.delete(); await isolator.partition(id+"-other").delete(); }
        return rows;
      `,
      );
      const signed = ["sid=signed", null, null, 0];
      const empty = [null, null, null, 0];
      expect(result).toEqual([
        ...Array<string>(5).fill("denied"),
        "undefined",
        signed,
        empty,
        empty,
        "denied",
        true,
        ["sid"],
        "ok",
        1,
        signed,
        signed,
        empty,
        empty,
        empty,
        empty,
        null,
        true,
        false,
        "signed",
        ["sid=signed; offline=ready", null, null, 0],
        ["seed=yes; sid=signed", null, null, 0],
        empty,
      ]);
      expect(handshakes).toEqual(["sid=signed"]);
      expect(deniedHits).toBe(0);
    } finally {
      server.stop(true);
    }
  },
  60_000,
);

test.each(LEVELS)(
  "%s holds a partition until the last isolate exits",
  async (level) => {
    const result = await runAt(
      level,
      `
        const id = "lifecycle-${level}", part = isolator.partition(id);
        const url = "https://example.test/";
        const seed = () => part.cookies.set({url, name:"theme", value:"dark", expires:Date.now()+600000});
        const listed = async () => (await isolator.partitions()).includes(id);
        const busy = () => part.delete().then(() => false, () => true);
        await part.delete();
        const first = await create({partition:id});
        const second = await create({partition:id});
        try {
          seed();
          const before = await part.usage();
          const live = [await listed(), await busy()];
          await first.terminate();
          live.push(await busy());
          await part.clear(["cache","local","indexedDB"]);
          const kept = part.cookies.get(url,"theme")?.value;
          const after = await part.usage();
          await part.clear();
          const cleared = [part.cookies.get(url,"theme"), await listed(), (await part.usage()).cookies];
          await second.terminate();
          seed();
          await part.clear(["cookies"]);
          const offline = [await listed(), part.cookies.get(url,"theme")];
          seed();
          await part.delete();
          return {live,usage:after,keptBytes:before.cookies > 0 && before.cookies === after.cookies,kept,cleared,offline,deleted:[await listed(),isolator.partition(id).cookies.get(url,"theme")]};
        } finally {
          await first.terminate();
          await second.terminate();
          await part.delete();
        }
      `,
    );
    const usage = { cookies: expect.any(Number), local: 0, indexedDB: 0, cache: 0 };
    expect(result).toEqual({
      live: [true, true, true],
      usage,
      keptBytes: true,
      kept: "dark",
      cleared: [null, false, 0],
      offline: [false, null],
      deleted: [false, null],
    });
  },
  60_000,
);

test("devtools reports current partition usage without cookie contents", async () => {
  const id = await run(`
    globalThis.__cookieGuest = await create({
      net:{websocket:["wss://example.test/*"],cookies:"own"},partition:"report-jar"
    });
    const part=isolator.partition("report-jar");
    part.cookies.set({url:"wss://example.test/",name:"test",value:"private-cookie-value",expires:Date.now()+600000});
    return __cookieGuest.id;
  `);
  try {
    const report = await app.send("isolates");
    const usage = await run('return isolator.partition("report-jar").usage();');
    expect(JSON.stringify(report)).not.toContain("private-cookie-value");
    expect(report).toContainEqual(
      expect.objectContaining({ id, partition: "report-jar", usage, net: expect.objectContaining({ cookies: "own" }) }),
    );
  } finally {
    await run(
      'await __cookieGuest.terminate();await isolator.partition("report-jar").delete();delete globalThis.__cookieGuest;',
    );
  }
});

test.each(LEVELS)(
  "%s grants TCP and WebSocket independently and exposes the running grants to devtools",
  async (level) => {
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request, server) {
        if (new URL(request.url).pathname === "/socket" && server.upgrade(request)) return;
        return new Response(null, { status: 404 });
      },
      websocket: {
        message(socket, message) {
          socket.send(message);
        },
      },
    });
    const port = server.port;
    const tcp = `127.0.0.1:${port}`;
    const ws = `ws://${tcp}/socket`;
    try {
      const id = await runAt(
        level,
        `
      const i=await create({name:"sockets",modules:["skathi:network"],net:{tcp:[${JSON.stringify(tcp)}],websocket:[${JSON.stringify(ws)}]},limits:{taskTime:2000}});
      globalThis.__skSocketIsolate=i;
      return i.id;`,
      );
      try {
        expect(await app.send("isolates")).toContainEqual(
          expect.objectContaining({
            id,
            name: "sockets",
            level,
            state: "running",
            modules: ["skathi:network"],
            net: { tcp: [tcp], websocket: [ws], fetch: [], cookies: "none" },
            partition: null,
            limits: { taskTime: 2000 },
          }),
        );
        expect(
          await runAt(
            level,
            `
        const i=globalThis.__skSocketIsolate;
        i.define("check","import * as net from 'skathi:network'; export async function go(url,port){const tcp=await net.TcpSocket.connect({host:'127.0.0.1',port}); await tcp.close(); let denied; try{await net.TcpSocket.connect({host:'localhost',port})}catch(e){denied=e.code} const echoed=await new Promise((resolve,reject)=>{const s=new WebSocket(url); s.onopen=()=>s.send('hello'); s.onmessage=e=>{resolve(e.data);s.close()};s.onerror=()=>reject(Error('WebSocket failed'));});return [Object.keys(net),'certificatePins' in net,typeof fetch,typeof WebSocketStream,denied,echoed]; }");
        return (await i.import("check")).call("go",${JSON.stringify(ws)},${port});`,
          ),
        ).toEqual([["TcpSocket"], false, "undefined", "undefined", "EFORBIDDEN", "hello"]);
      } finally {
        await runAt(level, "await globalThis.__skSocketIsolate.terminate(); delete globalThis.__skSocketIsolate;");
      }
    } finally {
      server.stop(true);
    }
  },
);

test.each(LEVELS)(
  "%s fs grants follow links to where they lead, let write grants read, and serve streams, handles, files and watches",
  async (level) => {
    const data = String(await app.eval("__SK_TEST_FILES__.dirs.data"));
    const root = join(data, `isolate-links-${Date.now()}`);
    mkdirSync(join(root, "granted"), { recursive: true });
    mkdirSync(join(root, "secret"));
    writeFileSync(join(root, "secret", "key.txt"), "secret");
    writeFileSync(join(root, "only.txt"), "only");
    symlinkSync(join(root, "secret"), join(root, "granted", "out"), process.platform === "win32" ? "junction" : "dir");
    try {
      const result = await runAt(
        level,
        `
      const root=${JSON.stringify(root.replaceAll("\\", "/"))};
      const i=await create({modules:["skathi:fs"],fs:{write:[root+"/granted",root+"/only.txt"]}});
      try {
        i.define("files", \`import * as mod from 'skathi:fs';
          const fs=mod.fs, code=p=>p.then(()=>"ok",e=>e.code);
          export async function go(root){
            const g=root+"/granted", out=[];
            out.push(await code(fs.readText(g+"/out/key.txt")), await code(fs.write(g+"/out/new.txt","x")),
              await code(fs.readText(root+"/secret/key.txt")), await fs.readText(root+"/only.txt"),
              await code(fs.write(root+"/only.txt","y",{atomic:true})));
            await fs.write(g+"/a.txt","atomic",{atomic:true});
            const writer=fs.writable(g+"/s.txt").getWriter(); await writer.write("streamed"); await writer.close();
            const bytes=[]; for await (const chunk of fs.readable(g+"/s.txt")) bytes.push(...chunk);
            const handle=await fs.open(g+"/s.txt",{read:true}); const read=await handle.read(8); await handle.close();
            const file=await fs.file(g+"/a.txt");
            out.push(new TextDecoder().decode(new Uint8Array(bytes)), new TextDecoder().decode(read), await file.text());
            const watcher=await fs.watch(g);
            const heard=(async()=>{ for await (const batch of watcher) if (batch.some(c=>c.path.endsWith("w.txt"))) return true; return false; })();
            await fs.write(g+"/w.txt","w");
            out.push(await heard); watcher.close();
            return out;
          }\`);
        return await (await i.import("files")).call("go",root);
      } finally { await i.terminate(); }
    `,
      );
      expect(result).toEqual([
        "EFORBIDDEN",
        "EFORBIDDEN",
        "EFORBIDDEN",
        "only",
        "EFORBIDDEN",
        "streamed",
        "streamed",
        "atomic",
        true,
      ]);
      expect(readFileSync(join(root, "only.txt"), "utf8")).toBe("only");
      expect(readdirSync(join(root, "secret"))).toEqual(["key.txt"]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
  60_000,
);

test("terminating an isolate drops its waiting file calls and the app's calls go on", async () => {
  const data = String(await app.eval("__SK_TEST_FILES__.dirs.data"));
  const root = join(data, `isolate-pending-${Date.now()}`);
  mkdirSync(root, { recursive: true });
  try {
    const result = await run(`
      const {fs}=__SK_TEST_FILES__;
      const root=${JSON.stringify(root.replaceAll("\\", "/"))};
      const i=await create({modules:["skathi:fs"],fs:{write:[root]}});
      i.define("queue","import * as mod from 'skathi:fs'; export function go(root){const block=new Uint8Array(1<<20); for(let n=0;n<48;n++) mod.fs.write(root+'/f'+n,block).catch(()=>{}); return 'queued';}");
      await (await i.import("queue")).call("go",root);
      const exit=await i.terminate();
      const settled=Date.now();
      await fs.write(root+"/app.txt","app");
      const appTook=Date.now()-settled;
      await new Promise(r=>setTimeout(r,100));
      const soon=(await fs.list(root)).length;
      await new Promise(r=>setTimeout(r,700));
      return [exit.reason,appTook<2000,soon===(await fs.list(root)).length];
    `);
    expect(result).toEqual(["terminated", true, true]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}, 60_000);

test.each(LEVELS)(
  "%s WebSocket grants keep their scheme, and unread messages and Blobs count against the budget",
  async (level) => {
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request, server) {
        if (server.upgrade(request)) return;
        return new Response(null, { status: 404 });
      },
      websocket: {
        backpressureLimit: 8 << 20,
        message(socket, message) {
          if (message !== "flood") return;
          const chunk = new Uint8Array(1 << 20);
          for (let n = 0; n < 6; n++) socket.send(chunk);
        },
      },
    });
    const base = `127.0.0.1:${server.port}`;
    try {
      const result = await runAt(
        level,
        `
      const base=${JSON.stringify(base)};
      const opened=async (i,url)=>i.evaluate("new Promise(r=>{try{const s=new WebSocket("+JSON.stringify(url)+");s.onopen=()=>{s.close();r('open')};s.onerror=()=>r('error')}catch(e){r(e.name)}})");
      const plain=await create({net:{websocket:["ws://"+base+"/socket"]}});
      const secure=await create({net:{websocket:["wss://"+base+"/*"],fetch:["http://"+base+"/*"]}});
      let checks;
      try {
        checks=[await opened(plain,"ws://"+base+"/socket"),await opened(plain,"http://"+base+"/socket"),
          await opened(plain,"ws://"+base+"/other"),await opened(secure,"ws://"+base+"/socket"),
          await opened(secure,"http://"+base+"/socket")];
      } finally { await plain.terminate(); await secure.terminate(); }
      const ended=i=>Promise.race([i.exited.then(e=>e.reason),new Promise(r=>setTimeout(()=>r("running"),15000))]);
      const pressure=async (message)=>{
        const i=await create({net:{websocket:["ws://"+base+"/*"]}});
        try {
          const held=await i.evaluate("globalThis.held = new Blob([new Uint8Array(60<<20)]); held.size");
          const reply=await i.evaluate("new Promise(r=>{const s=new WebSocket('ws://"+base+"/flood');s.onopen=()=>{s.send("+JSON.stringify(message)+");const until=performance.now()+8000;while(performance.now()<until){}r('survived')}})").catch(e=>e.code);
          return [held,reply==="survived" ? i.state : await ended(i),reply];
        } finally { await i.terminate(); }
      };
      const control=await pressure("quiet");
      const flood=await pressure("flood");
      const blob=await create({modules:["skathi:fs"],fs:{read:[__SK_TEST_FILES__.dirs.data]}});
      try {
        const made=blob.evaluate("new Blob([new Uint8Array(80<<20)]).size").catch(e=>e.code);
        return [control,checks,flood,await ended(blob),await made];
      } finally { await blob.terminate(); }
    `,
      );
      const [control, ...checks] = result as unknown[];
      expect<unknown[]>([
        [60 << 20, "timeout", "timeout"],
        [60 << 20, "running", "survived"],
      ]).toContainEqual(control);
      expect(checks).toEqual([
        ["open", "open", "TypeError", "TypeError", "TypeError"],
        [60 << 20, "memory", "memory"],
        "memory",
        "memory",
      ]);
    } finally {
      server.stop(true);
    }
  },
  60_000,
);

test.each(LEVELS)("%s a wildcard fetch grant reaches no private address however the URL spells it", async (level) => {
  let hits = 0;
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch() {
      hits++;
      return new Response("reached");
    },
  });
  const port = server.port;
  try {
    const result = await runAt(
      level,
      `
      const i=await create({net:{fetch:["http://*:${port}/*"]}});
      try {
        return await i.evaluate(\`Promise.all(["http://localhost:${port}/","http://0.0.0.0:${port}/","http://[::]:${port}/","http://[::ffff:127.0.0.1]:${port}/","http://2130706433:${port}/","http://0x7f.1:${port}/"].map(u=>fetch(u).then(()=>"reached",e=>e.name)))\`);
      } finally { await i.terminate(); }
    `,
    );
    expect(result).toEqual(Array.from({ length: 6 }, () => "TypeError"));
    expect(hits).toBe(0);
  } finally {
    server.stop(true);
  }
});

test("process clone errors identify the limit or value and leave pending transfers attached", async () => {
  expect(
    await runAt(
      "process",
      `
      const i = await create({});
      try {
        const failures = [];
        for (const source of [
          "Array.from({ length: 16384 }, (_, k) => k)",
          "Array.from({ length: 100 }).reduce(v => ({ child: v }), null)",
          "new ArrayBuffer(8, { maxByteLength: 16 })",
          "/app/i",
          "({ get bad() { throw new RangeError('getter'); } })",
        ]) {
          try { await i.evaluate(source); } catch (e) { failures.push([e.name, e.message]); }
        }
        failures.push(await i.evaluate(\`
          const bytes = new ArrayBuffer(8);
          try { postMessage({ bytes, items: Array(16384).fill(0) }, [bytes]); }
          catch (e) { [e.name, e.code, bytes.byteLength]; }
        \`));
        return failures;
      } finally { await i.terminate(); }
    `,
    ),
  ).toEqual([
    ["DataCloneError", expect.stringContaining("16384 nodes")],
    ["DataCloneError", expect.stringContaining("96 levels")],
    ["DataCloneError", expect.stringContaining("resizable ArrayBuffer")],
    ["DataCloneError", expect.stringContaining("RegExp")],
    ["RangeError", "getter"],
    ["DataCloneError", 25, 8],
  ]);
});

test.each(LEVELS)("%s receives resizable app buffers and detaches the sender", async (level) => {
  expect(
    await runAt(
      level,
      `
    const i=await create({});
    try {
      await i.evaluate("onmessage=e=>postMessage([e.data.resizable,e.data.maxByteLength,new Uint8Array(e.data)[1]]); 0");
      const original=new ArrayBuffer(3,{maxByteLength:32});new Uint8Array(original)[1]=42;
      const message=new Promise(ok=>i.onmessage=e=>ok(e.data));i.postMessage(original,[original]);
      return [original.byteLength,await message];
    } finally {await i.terminate();}
  `,
    ),
  ).toEqual([0, [true, 32, 42]]);
});

test("terminating a VM in a native loop releases its thread slot before exit", async () => {
  expect(
    await run(`
    const live=[];
    try{
      for(let n=0;n<16;n++)live.push(await create({}));
      const refused=await create({}).then(j=>j.terminate(),e=>e instanceof IsolateError);
      const i=live[0], entered=new Promise(r=>i.onmessage=r);
      const pending=i.evaluate("postMessage('starting'); for (;;) new URL('http://a/b')").then(x=>x,e=>e.code??e.message);
      await entered; await new Promise(r=>setTimeout(r,50));
      const start=Date.now();const exit=await i.terminate();
      const elapsed=Date.now()-start;
      live.push(await create({}));
      return [refused,exit.reason,await pending,elapsed<1000,Date.now()-start<2000];
    }finally{await Promise.all(live.map(i=>i.terminate()))}
  `),
  ).toEqual([true, "terminated", "terminated", true, true]);
}, 40_000);

describe.each(LEVELS)("%s isolates", (level) => {
  const run = (source: string, timeout?: number) => runAt(level, source, timeout);

  test("imports modules, resolves dependencies and clones data across the isolate boundary", async () => {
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
      level,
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
    if (await run(`return isolator.supports("${level}").wasm`)) {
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
        const large = new ArrayBuffer(64*1024*1024);
        let code;try{i.postMessage(large,[large])}catch(e){code=e.code;}
        return [b.byteLength,values,code,large.byteLength,await i.evaluate("6*7")];
      } finally {native.free();await i.terminate();}
    `),
    ).toEqual([0, [7, 9], "busy", 64 * 1024 * 1024, 42]);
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

  test("the main globals and HTML Image survive isolate creation and disposal", async () => {
    expect(
      await run(`
      const names = () => Object.getOwnPropertyNames(globalThis).sort().join(" ");
      const before = names(), html = Image;
      const i = await create({});
      const during = names(), m = await i.memory();
      const disposed = await i[Symbol.asyncDispose]();
      return [before === during && during === names(), html === Image, Image.name, Number.isSafeInteger(m.heapSize) && m.heapSize >= 0,
        m.heapCapacity > 0 && m.heapCapacity >= m.heapSize, m.external >= 0, disposed === undefined, (await i.exited).reason];
    `),
    ).toEqual([true, true, "Image", true, true, true, true, "terminated"]);
  });

  test("reserved definitions and over-budget definitions throw synchronously", async () => {
    expect(
      await run(`
      const i = await create({});
      try {
        const codes = [];
        for (const prefix of ["skathi:", "node:", "host:", "native:"]) {
          try { i.define(prefix+"example",""); } catch (e) { codes.push([e instanceof IsolateError,e.code]); }
        }
        try { i.define("large", " ".repeat(64*1024*1024)); } catch (e) { codes.push([e instanceof IsolateError,e.code]); }
        return [codes, (await i.exited).reason];
      } finally { await i.terminate(); }
    `),
    ).toEqual([[...Array.from({ length: 4 }, () => [true, "denied"]), [true, "memory"]], "memory"]);
  }, 60_000);

  test("the app services timers during a burst of empty console messages", async () => {
    // A realm shares the app thread, so the app timer can only run between realm tasks.
    const burst = `(async () => {
      const sharedThread = ${level === "realm"};
      postMessage("starting");
      const end = performance.now() + 500;
      let lines = 0;
      while (lines < 5000) {
        if (sharedThread && lines > 0 && lines % 500 === 0) await new Promise(r => setTimeout(r, 0));
        console.log("");
        lines++;
      }
      while (!sharedThread && performance.now() < end) {}
      return lines;
    })()`;
    expect(
      await run(`
      const i=await create({name:"console-rate"});
      try {
        const started=new Promise(resolve=>i.onmessage=resolve);
        const task=i.evaluate(${JSON.stringify(burst)});
        await started;
        const first=await Promise.race([task.then(()=>"task"),new Promise(r=>setTimeout(()=>r("tick"),0))]);
        return [first,await task];
      }finally{await i.terminate()}
    `),
    ).toEqual(["tick", 5000]);
  });

  test("limits pending calls independently in both directions", async () => {
    expect(
      await run(`
      const i=await create({expose:{test:{wait:()=>new Promise(()=>{})}}});
      try {
        i.define("probe","import {wait} from 'host:test'; export async function fill(){ for(let n=0;n<1024;n++) wait().catch(()=>{}); try {await wait()} catch(e){return e.name} }");
        const module=await i.import("probe");
        const outbound=await module.call("fill");
        const pending=Array.from({length:1024},()=>i.evaluate("new Promise(()=>{})").catch(e=>e.code));
        let inbound;try{await i.memory()}catch(e){inbound=e.name}
        await i.terminate();
        return [outbound,inbound,(await Promise.all(pending)).every(x=>x==="terminated")];
      }finally{await i.terminate()}
    `),
    ).toEqual(["RangeError", "RangeError", true]);
  }, 60_000);

  test("internal module keys stay private after the resolver supplies source", async () => {
    expect(
      await run(`
      const requests=[];
      const i=await create({resolve:(key,from)=>{requests.push([key,from]);return "export default 42"}});
      try {
        i.define("root",{url:"plugin:root",source:"export async function go(){return (await import('./math')).default}"});
        const result=await (await i.import("root")).call("go");
        const key="node:skathi-isolate/11:plugin:root./math";
        const errors=[];
        for(const call of [()=>i.import(key),()=>i.evaluate("import("+JSON.stringify(key)+")")]) {
          try{await call()}catch(e){errors.push(e.name)}
        }
        return [result,requests,errors];
      }finally{await i.terminate()}
    `),
    ).toEqual([42, [["./math", "plugin:root"]], ["IsolateError", "IsolateError"]]);
  });

  test("resolved module sources stay within the isolate lifetime byte budget", async () => {
    expect(
      await run(
        `
      const pad=" ".repeat(1 << 20);
      const i=await create({resolve:s=>({source:"export default 1;"+pad,url:"plugin:"+s})});
      try {
        i.define("root","export async function load(){ for(let k=0;k<70;k++) await import('./m'+k); }");
        const m=await i.import("root");
        const outcome=await m.call("load").then(()=>"finished",e=>e.code);
        return [outcome,outcome==="memory" ? (await i.exited).reason : i.state];
      }finally{await i.terminate()}
    `,
        60_000,
      ),
    ).toEqual(["memory", "memory"]);
  }, 70_000);

  test("callback identity, receiver capacity and collection hold in both directions", async () => {
    expect(
      await run(
        `
      let keep=[], batches=0;
      const i=await create({expose:{events:{hold:(...fs)=>{keep.push(...fs);return keep.length}}}});
      try {
        i.define("events", "import {hold} from 'host:events'; let last; const one=()=>1; export function receive(...fs){if(!last)last=fs[0];return fs.every(f=>f===last)} export async function fill(){return hold(...Array.from({length:4096},()=>()=>0))} export function unique(){return hold(()=>0)} export function same(){return one}");
        const m=await i.import("events"), f=()=>0, fs=Array(1000).fill(f);
        // Let subsequent replies unwind the delivery that returned the proxy before forcing GC.
        let a=await m.call("same"), b=await m.call("same");
        const stable=a===b; a=null;b=null;
        for(let n=0;n<100;n++){
          const replies=await Promise.all(Array.from({length:10},()=>m.call("receive",...fs)));
          batches+=replies.filter(Boolean).length;
        }
        for(let n=0;n<3;n++){await new Promise(r=>setTimeout(r,10));__SK_TEST_GC__.collect();}
        const full=await m.call("fill");
        let over;try{await m.call("unique")}catch(e){over=e.name}
        keep=[];
        for(let n=0;n<10;n++){await new Promise(r=>setTimeout(r,10));__SK_TEST_GC__.collect();try{await m.call("unique");break}catch{}}
        return [batches,stable,full,over,keep.length];
      }finally{await i.terminate()}
    `,
        180_000,
      ),
    ).toEqual([1000, true, 4096, "RangeError", 1]);
  }, 190_000);

  test("deadline covers timers, message handlers, callback handles and chained microtasks", async () => {
    expect(
      await run(
        `
      const reasons=[];
      const burn="const until=performance.now()+800; while(performance.now()<until){}";
      for(const mode of ["timer","message","callback","microtask"]){
        const i=await create({limits:{taskTime:120}});
        try {
          let pending;
          if(mode==="timer") await i.evaluate("setTimeout(()=>{"+burn+"},20);0");
          if(mode==="message"){await i.evaluate("onmessage=()=>{"+burn+"};0");i.postMessage(null)}
          if(mode==="callback"){
            i.define("cb","export function make(){return ()=>{"+burn+"}}");
            pending=(await (await i.import("cb")).call("make"))().catch(e=>e.code);
          }
          if(mode==="microtask") pending=i.evaluate("let p=Promise.resolve(); for(let n=0;n<32;n++)p=p.then(()=>{const t=performance.now()+12;while(performance.now()<t){}});p").catch(e=>e.code);
          const ticking=await new Promise(r=>setTimeout(()=>r(i.state==="running"),5));
          reasons.push([mode,(await i.exited).reason,ticking]);
          await pending;
        }finally{await i.terminate()}
      }
      return reasons;
    `,
        30_000,
      ),
    ).toEqual(
      ["timer", "message", "callback", "microtask"].map((kind) => [
        kind,
        "timeout",
        level !== "realm" || kind === "timer",
      ]),
    );
  }, 40_000);

  test("reload terminates live isolates and rejects pending calls", async () => {
    const boot = Number(await app.eval("__SK_TEST_ISOLATOR_BOOT__"));
    await run(`
      const i=await create({});globalThis.__SK_TEST_OLD__={i,pending:i.evaluate("new Promise(()=>{})").catch(e=>e.code)};
      return i.state;
    `);
    await app.eval("location.reload(); 'asked'");
    const until = Date.now() + 20_000;
    while (Number(await app.eval("__SK_TEST_ISOLATOR_BOOT__")) === boot) {
      if (Date.now() > until) throw new Error("The new isolate test graph did not start");
      await Bun.sleep(20);
    }
    if (level === "process") expect(helpers()).toEqual([]);
    expect(
      await run(`
      const {i,pending}=__SK_TEST_OLD__,exit=await i.exited;
      const remaining=isolator.list().length, live=[];
      try{
        for(let n=0;n<${level === "process" ? 8 : 1};n++) live.push(await create({}));
        return [exit.reason,i.state,await pending,remaining,Number.isInteger(exit.exitCode)];
      }finally{await Promise.all(live.map(i=>i.terminate()));}
    `),
    ).toEqual(["terminated", "closed", "terminated", 0, level === "process"]);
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
        [{limits:{memory:${level === "vm" ? 8 << 20 : 192 << 20}}},"const xs=[];while(true)xs.push(new Array(8192).fill(xs.length))",false],
        [{},"new Promise(()=>{})",true]
      ]) {
        let i;
        try { i=await create(options); } catch(e) { outcomes.push([e instanceof IsolateError,e.code]); continue; }
        const pending=i.evaluate(src).catch(e=>[e instanceof IsolateError,e.code]);
        if(terminate) await i.terminate();
        const exit=await i.exited; outcomes.push([exit.reason,await pending,i.state,(await i.terminate())===exit]);
      }
      const survivor=await create({});try {return [outcomes,await survivor.evaluate("6*7")];}finally{await survivor.terminate();}
    `),
    ).toEqual([
      ["closed", "timeout", "memory", "terminated"].map((code) =>
        code === "memory" && level === "realm" ? [true, "unsupported"] : [code, [true, code], "closed", true],
      ),
      42,
    ]);
  }, 60_000);
});

test.each(LEVELS)("%s scopes both Web Storage areas and hands off a partition", async (level) => {
  expect(
    await runAt(
      level,
      `
 const id="areas-${level}", part=isolator.partition(id),other=isolator.partition(id+"-other");
 const opts={partition:id,storage:{local:{quota:16},session:{quota:16}}};
 const rows=[];
 const refused=async options=>{
   let i;
   try {i=await create(options);return false} catch(e){return e.code==="denied"}finally{await i?.terminate()}
 };
 await part.delete();await other.delete();
 localStorage.test="app";
 try {
   rows.push(await refused({storage:{local:true}}),await refused({storage:{session:{quota:(16<<20)+1}}}));
   let i=await create({partition:id});
   try{
    rows.push(await i.evaluate("['localStorage','sessionStorage','Storage','indexedDB','IDBFactory','IDBKeyRange'].every(name=>!(name in globalThis))"));
   }finally{await i.terminate()}
   i=await create({storage:{session:true}});
   try{rows.push(await i.evaluate("typeof localStorage==='undefined' && (sessionStorage.a='one')==='one'"))}finally{await i.terminate()}
   await part.local.set("test","ok");
   i=await create(opts);
   try {
    rows.push(await i.evaluate("Object.keys(localStorage).join()==='test' && localStorage.test==='ok' && !sessionStorage.length"));
    rows.push(await i.evaluate("([localStorage,sessionStorage]).every(s=>{s.clear();s.abcdef='😀';try{s.setItem('z','')}catch(e){return e.name==='QuotaExceededError' && s.length===1 && s.key(0)==='abcdef'}return false})"));
    rows.push((await part.usage()).local>0,(await part.local.keys()).join()==="abcdef",await part.local.delete("abcdef"));
    await part.local.set("test","one");
    rows.push(await i.evaluate("localStorage.getItem('test')==='one' && delete localStorage.test"));
    rows.push(await part.local.get("test")===null);
    const sibling=await create({...opts,partition:id+"-other"});
    try{rows.push(await sibling.evaluate("localStorage.length===0 && sessionStorage.length===0"))}finally{await sibling.terminate()}
    rows.push(await refused({...opts,level:"process"}));
    if("${level}"!=="process"){
      const same=await create(opts);
      try{await same.evaluate("localStorage.test='vm'");rows.push(await i.evaluate("localStorage.test==='vm'"))}finally{await same.terminate()}
      rows.push(await refused({...opts,storage:{local:true}}));
    }else rows.push(await refused({...opts,level:"vm"}));
    await part.clear(["local"]);
    rows.push(await i.evaluate("!localStorage.length && sessionStorage.length===1"));
    await i.evaluate("localStorage.test='next'");
   }finally{await i.terminate()}
   i=await create({...opts,level:"${level === "process" ? "vm" : "process"}"});
   try{rows.push(await i.evaluate("localStorage.test==='next' && !sessionStorage.length"))}finally{await i.terminate()}
   rows.push(await part.local.get("test")==="next",localStorage.test==="app");
   await part.local.clear();
   rows.push((await part.usage()).local===0);
   return rows.map((ok,n)=>ok?null:n).filter(n=>n!==null);
 }finally{delete localStorage.test;await part.delete();await other.delete()}
 `,
    ),
  ).toEqual([]);
});

const databaseSource = `
globalThis.request = r => new Promise((ok,fail) => {
 r.onsuccess = () => ok(r.result); r.onerror = () => fail(r.error)
});
globalThis.openDb = async (version=1) => {
 const r=indexedDB.open("shared",version);
 r.onupgradeneeded=event=>{
   if(event.oldVersion===0) r.result.createObjectStore("rows",{keyPath:"key"}).createIndex("value","value");
 };
 return globalThis.db=await request(r);
};
globalThis.writeRow=value=>new Promise((ok,fail)=>{
 const tx=db.transaction("rows","readwrite");
 tx.oncomplete=()=>ok(true);tx.onabort=()=>fail(tx.error);
 tx.objectStore("rows").put({key:1,value});
});
globalThis.readRow=async()=> (await request(db.transaction("rows").objectStore("rows").get(1)))?.value ?? null;
0`;

test.each(LEVELS)(
  "%s isolates IndexedDB connections, transactions and disk quota",
  async (level) => {
    const result = await runAt(
      level,
      `
 const id="databases-${level}",part=isolator.partition(id),other=isolator.partition(id+"-other");
 const opts={partition:id,storage:{indexedDB:{quota:1<<20}}};
 const open=async options=>{
   const i=await create(options);
   await i.evaluate(${JSON.stringify(databaseSource)});
   return i;
 };
 await part.delete();await other.delete();
 const rows=[];
 const appDb=await new Promise((ok,fail)=>{const r=indexedDB.open("only-app");r.onsuccess=()=>ok(r.result);r.onerror=()=>fail(r.error)});
 let i;
 try{
   rows.push(await create({storage:{indexedDB:true}}).then(async i=>{await i.terminate();return false},e=>e.code==="denied"));
   i=await open(opts);
   rows.push(await i.evaluate("indexedDB.databases().then(d=>!d.length)"));
   rows.push(await i.evaluate("openDb().then(()=>writeRow('first'))"));
   rows.push(await i.evaluate("request(db.transaction('rows').objectStore('rows').index('value').openCursor(IDBKeyRange.only('first'))).then(c=>c.primaryKey===1 && c.value.value==='first')"));
   const j=await open({...opts,partition:id+"-other"});
   try{rows.push(await j.evaluate("openDb().then(readRow).then(v=>v===null)"));await j.evaluate("writeRow('other')")}finally{await j.terminate()}
   rows.push(await i.evaluate("writeRow(new Uint8Array(2<<20)).then(()=>false,e=>e.name==='QuotaExceededError' && e.requested>0 && e.quota>0)"));
   rows.push(await i.evaluate("readRow().then(v=>v==='first')"));
   rows.push(await i.evaluate("(()=>{const t=db.transaction('rows','readwrite'),s=t.objectStore('rows'); try{s.put({key:2,value:new Uint8Array(17<<20)});return false}catch(e){return e.name==='QuotaExceededError'}finally{t.abort()}})()"));
   rows.push(await i.evaluate("(()=>{const t=db.transaction('rows'),s=t.objectStore('rows'); try{for(let n=0;n<300;n++)s.openCursor();return false}catch(e){return e.name==='QuotaExceededError'}finally{t.abort()}})()"));
   const used=(await part.usage()).indexedDB;
   rows.push(used>0,!(await indexedDB.databases()).some(d=>d.name==='shared'));
   await new Promise((ok,fail)=>{
     i.onmessage=()=>ok();
     i.evaluate("(()=>{const t=db.transaction('rows','readwrite'),s=t.objectStore('rows');s.put({key:1,value:'lost'}).onsuccess=()=>{postMessage(true);for(;;){}}})()").catch(fail)
   });
   await i.terminate();
   i=await open({...opts,level:"${level === "process" ? "vm" : "process"}"});
   rows.push(await i.evaluate("openDb().then(readRow).then(v=>v==='first')"));
   await i.evaluate("globalThis.closedDb=new Promise(ok=>{let changed=false;db.onversionchange=e=>changed=e.newVersion===null;db.onclose=()=>ok(changed)});0");
   await part.clear(["indexedDB"]);
   rows.push(await i.evaluate("closedDb"),await i.evaluate("indexedDB.databases().then(d=>!d.length)"));
   await i.evaluate("openDb().then(()=>writeRow('second')).then(()=>db.close())");
   await i.evaluate("request(indexedDB.deleteDatabase('shared'))");
   rows.push((await part.usage()).indexedDB<used);
   return rows.map((ok,n)=>ok?null:n).filter(n=>n!==null);
 } finally{appDb.close();indexedDB.deleteDatabase("only-app");await i?.terminate();await part.delete();await other.delete()}
 `,
    );
    expect(result).toEqual([]);
  },
  45000,
);

test.each(LEVELS)(
  "%s clones IndexedDB values, rolls back constraints and bounds live handles",
  async (level) => {
    expect(
      await runAt(
        level,
        `
 const id="idb-api-${level}",part=isolator.partition(id);
 await part.delete();
 const i=await create({partition:id,storage:{indexedDB:true}});
 try{
   await i.evaluate(${JSON.stringify(databaseSource)});
   return await i.evaluate(${JSON.stringify(`(async()=>{
     await openDb();
     const value={date:new Date(100),map:new Map([["a",42]]),bytes:new Uint8Array([9,8]),blob:new Blob(["cloned"])};
     const written=writeRow(value);
     value.bytes.fill(0);
     await written;
     const copy=await readRow();
     const cloned=copy.date.getTime()===100 && copy.map.get('a')===42 && copy.bytes[0]===9 && await copy.blob.text()==='cloned';
     const aborted=await new Promise(ok=>{
       const tx=db.transaction("rows","readwrite"),s=tx.objectStore("rows");
       tx.oncomplete=()=>ok(false);
       tx.onabort=()=>ok(tx.error?.name==="ConstraintError");
       s.add({key:2});s.add({key:1});
     });
     const rows=db.transaction("rows").objectStore("rows");
     const keys=await request(rows.getAllKeys());
     const rollback=aborted && keys.length===1 && keys[0]===1 && await request(rows.count())===1;
     const connections=[];
     let limited=false;
     try{for(let n=0;n<80;n++)connections.push(await request(indexedDB.open("shared")))}
     catch(e){limited=e.name==="QuotaExceededError" && connections.length>0}
     finally{for(const conn of connections)conn.close()}
     const txs=[];
     let bounded=false;
     try{for(let n=0;n<150;n++)txs.push(db.transaction("rows"))}
     catch(e){bounded=e.name==="QuotaExceededError" && txs.length>0}
     finally{for(const tx of txs)tx.abort()}
     return {cloned,rollback,limited,bounded};
   })()`)});
 }finally{await i.terminate();await part.delete()}
 `,
      ),
    ).toEqual({ cloned: true, rollback: true, limited: true, bounded: true });
  },
  45000,
);

test("two VM clients coordinate a blocked upgrade on one partition", async () => {
  expect(
    await run(`
 const options={partition:"blocked-db",storage:{indexedDB:true}};
 const part=isolator.partition(options.partition);await part.delete();
 const a=await create(options),b=await create(options);
 try{
  await a.evaluate(${JSON.stringify(databaseSource)});
  await a.evaluate("openDb().then(()=>{globalThis.changed=new Promise(ok=>db.onversionchange=e=>ok(e.newVersion))})");
  await b.evaluate("globalThis.upgrade=indexedDB.open('shared',2);globalThis.blocked=new Promise(ok=>upgrade.onblocked=e=>ok(e.oldVersion));globalThis.opened=new Promise(ok=>upgrade.onsuccess=()=>ok(upgrade.result.version));0");
  const values=await Promise.all([a.evaluate("changed"),b.evaluate("blocked")]);
  await a.evaluate("db.close()");
  return [...values,await b.evaluate("opened")];
 }finally{await a.terminate();await b.terminate();await part.delete()}
 `),
  ).toEqual([2, 1, 2]);
}, 45000);

test.each(LEVELS)(
  "%s keeps fetch modes, redirects and eviction inside the granted cache",
  async (level) => {
    let hits = 0,
      validated = 0;
    const started = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      async fetch(req) {
        const path = new URL(req.url).pathname;
        if (path === "/allowed/jump")
          return new Response(null, { status: 301, headers: { location: "/private", "cache-control": "max-age=600" } });
        if (path === "/wait") {
          started.resolve();
          await release.promise;
        }
        if (path === "/started") {
          await started.promise;
          return new Response(null);
        }
        if (path === "/release") {
          release.resolve();
          return new Response(null);
        }
        if (req.headers.get("if-none-match") === '"entry"') {
          validated++;
          return new Response(null, { status: 304, headers: { "cache-control": "max-age=600" } });
        }
        const value = String(++hits);
        return new Response(path.startsWith("/large") ? value.repeat(1700) : value, {
          headers: { "cache-control": "max-age=600", etag: '"entry"', "set-cookie": "test=only-network" },
        });
      },
    });
    try {
      const result = await runAt(
        level,
        `
 const root="http://127.0.0.1:${server.port}",id="http-${level}",part=isolator.partition(id),other=isolator.partition(id+"-other");
 const opts={partition:id,net:{fetch:[root+"/*"],cache:{quota:32768}}};
 let i;
 const read=(path,cache="default")=>i.evaluate("fetch("+JSON.stringify(root+path)+",{mode:'same-origin',cache:"+JSON.stringify(cache)+"}).then(r=>r.text())");
 const miss=async(path,cache="only-if-cached")=>read(path,cache).then(()=>false,e=>e.name==="TypeError");
 const rows=[];
 await part.delete();await other.delete();
 try{
   for(const o of [{net:opts.net},{partition:id,net:{cache:true,fetch:[]}}]){
     rows.push(await create(o).then(async i=>{await i.terminate();return false},e=>e.code==="denied"))
   }
   const appValue=await (await fetch(root+"/value")).text();
   i=await create({partition:id,net:{fetch:opts.net.fetch}});
   rows.push(await miss("/value"),await read("/value")!==appValue,(await part.usage()).cache===0);
   await i.terminate();
   i=await create(opts);
   rows.push(await miss("/value"));
   const value=await read("/value");
   rows.push(value!==appValue,(await part.usage()).cache>0);
   rows.push(await read("/value")===value,await read("/value","force-cache")===value,await read("/value","only-if-cached")===value);
   rows.push(await read("/value","no-cache")===value,await read("/value","no-store")!==value);
   const replaced=await read("/value","reload");
   rows.push(replaced!==value,await (await fetch(root+"/value",{cache:"force-cache"})).text()===appValue);
   await read("/allowed/jump");
   await i.terminate();
   i=await create({...opts,partition:id+"-other"});
   rows.push(await miss("/value"),await read("/value")!==replaced);
   await i.terminate();
   i=await create({...opts,net:{...opts.net,fetch:[root+"/allowed/*","http://*:${server.port}/value"]}});
   rows.push(await miss("/private"),await miss("/allowed/jump"),await miss("/value"));
   await i.terminate();
   i=await create(opts);
   rows.push(await read("/value","only-if-cached")===replaced);
   for(let n=0;n<21;n++)await read("/large/"+n);
   const bytes=(await part.usage()).cache;
   rows.push(bytes>0 && bytes<=opts.net.cache.quota,await miss("/large/0"));
   await i.terminate();
   i=await create({...opts,net:{...opts.net,cache:{quota:8192}}});
   rows.push(await miss("/large/20"));
   const waiting=read("/wait");
   await fetch(root+"/started",{cache:"no-store"});
   await part.clear(["cache"]);
   await fetch(root+"/release",{cache:"no-store"});
   await waiting;
   rows.push((await part.usage()).cache===0,await miss("/wait"));
   await i.terminate();
   rows.push((await other.usage()).cache>0);
   await other.clear(["cache"]);
   rows.push((await other.usage()).cache===0);
   return rows.map((ok,n)=>ok?null:n).filter(n=>n!==null);
 }finally{await i?.terminate();await part.delete();await other.delete()}
 `,
      );
      expect(result).toEqual([]);
      expect(validated).toBe(1);
    } finally {
      release.resolve();
      server.stop(true);
    }
  },
  45000,
);

test.each(LEVELS)(
  "%s reopens all disk grants after a host restart",
  async (level) => {
    const dataDir =
      process.platform === "win32"
        ? mkdtempSync(join(tmpdir(), ("restart-" + level).padEnd(130 - tmpdir().length - 7, "a")))
        : undefined;
    let hits = 0;
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch() {
        return new Response(String(++hits), { headers: { "cache-control": "max-age=600" } });
      },
    });
    try {
      for (const first of [true, false]) {
        const host = await launch({
          app: "packages/test/apps/isolator/src/main.ts",
          label: "storage-restart-" + level,
          env: {
            SK_APP_NAME: "sk-isolate-restart-" + process.pid,
            ...(dataDir ? { SK_DATA_DIR: dataDir } : {}),
          },
        });
        try {
          const sealed = process.platform === "win32";
          const folder = String(
            await host.eval(
              sealed
                ? "__SK_TEST_STORAGE__.setStorageFolder(__SK_TEST_STORAGE__.folder,{encrypted:true})"
                : "__SK_TEST_STORAGE__.folder",
            ),
          );
          const units = String.raw`["\ud800", "\udc00", "\udc00\ud800", "\ud800\udc00", "\ufffd", "\u0000", "\ufffe", "\uffff", "\ud800\ud800\udc00"]`;
          const probe = `(() => {
            const keys = ${units};
            if (${first}) for (const k of keys) localStorage.setItem(k, k);
            return keys.every(k => localStorage.getItem(k) === k && Object.keys(localStorage).includes(k));
          })()`;
          expect(await host.eval(probe)).toBe(true);
          if (first) await host.eval("__SK_TEST_STORAGE__.flush()");
          const result = await runAt(
            level,
            `
 const id="restart-${level}".padEnd(64,"a"),part=isolator.partition(id),url="http://127.0.0.1:${server.port}/restart";
 if(${first})await part.delete();
 const keys=${units};
 const quota=2*("savedyes".length+2*keys.join("").length);
 const i=await create({partition:id,storage:{local:{quota},session:true,indexedDB:true},net:{fetch:[url],cache:true}});
 try{
 await i.evaluate(${JSON.stringify(databaseSource)});
 await i.evaluate("openDb().then(()=>true)");
 if(${first})await i.evaluate("localStorage.saved='yes';sessionStorage.tmp='temp';writeRow('kept')");
 const exact=await i.evaluate(${JSON.stringify(probe)});
 const full=await i.evaluate("(()=>{try{localStorage.x=''}catch(e){return e.name==='QuotaExceededError'}return false})()");
 const names=await part.local.keys();
 const shared=await Promise.all(keys.map(async k=>names.includes(k) && await part.local.get(k)===k));
 const body=await i.evaluate("fetch("+JSON.stringify(url)+").then(r=>r.text())");
 return [exact,full,shared.every(Boolean),body,await i.evaluate("localStorage.saved"),await i.evaluate("readRow()"),await i.evaluate("sessionStorage.getItem('tmp')")];
 }finally{await i.terminate();if(!${first})await part.delete()}
 `,
            30000,
            host,
          );
          expect(result).toEqual([true, true, true, "1", "yes", "kept", first ? "temp" : null]);
          if (first && sealed) {
            const key = Buffer.from(("restart-" + level).padEnd(64, "a")).toString("hex");
            const data = join(folder, "isolates", key);
            const http = join(folder, "cache", "isolates", key, "http");
            expect(readFileSync(join(data, "localStorage.sealed")).includes("saved")).toBeFalse();
            const files = readdirSync(join(data, "idb")).filter((n) => n.endsWith(".sqlite3"));
            expect(files.length).toBeGreaterThan(0);
            for (const f of files) expect(readFileSync(join(data, "idb", f)).includes("SQLite format 3")).toBeFalse();
            expect(readFileSync(join(http, "mode"), "utf8").startsWith("sealed ")).toBeTrue();
            expect(readdirSync(http).some((n) => n.endsWith(".e"))).toBeTrue();
          }
        } finally {
          await host.close();
        }
      }
      expect(hits).toBe(1);
    } finally {
      server.stop(true);
      if (dataDir) {
        for (let attempt = 0; ; attempt++) {
          try {
            await rm(dataDir, { recursive: true, force: true });
            break;
          } catch (e) {
            const code = e instanceof Error && "code" in e ? e.code : undefined;
            if (attempt === 10 || (code !== "EBUSY" && code !== "EPERM" && code !== "ENOTEMPTY")) {
              console.warn("Could not remove the restart test directory", dataDir, e);
              break;
            }
            await Bun.sleep(100);
          }
        }
      }
    }
  },
  60000,
);

test.each(LEVELS)(
  "%s can reopen a full local area after a rejected write",
  async (level) => {
    expect(
      await runAt(
        level,
        `
 const partition="at-limit-"+${JSON.stringify(level)},part=isolator.partition(partition);
 const quota=16<<20,opts={partition,storage:{local:{quota}}};
 await part.delete();
 let i;
 try{
   i=await create(opts);
   await i.evaluate("localStorage.k='漢'.repeat((16<<19)-1);0");
   const denied=await i.evaluate("(()=>{try{localStorage.z='over'}catch(e){return e.name==='QuotaExceededError' && !localStorage.z}return false})()");
   await i.terminate();
   i=await create(opts);
   return [denied,await i.evaluate("localStorage.length===1 && localStorage.k.length===(16<<19)-1")];
 }finally{await i?.terminate();await part.delete()}
 `,
        60000,
      ),
    ).toEqual([true, true]);
  },
  75000,
);

test("a stopped VM hands its last completed write to the next holder", async () => {
  expect(
    await run(`
 const partition="last-write",part=isolator.partition(partition),opts={partition,storage:{local:true}};
 let i;await part.delete();
 try{
   for(let n=0;n<12;n++){
    i=await create(opts);
    const started=new Promise(resolve=>i.onmessage=resolve);
    const pending=i.evaluate("localStorage.k='"+n+"';postMessage(1);while(true)localStorage.k='"+n+"'").catch(()=>{});
    await started;
    await i.terminate();
    i=await create(opts);
    if(await i.evaluate("localStorage.k")!==String(n))return false;
    await i.terminate();await pending;
   }
   return true;
 }finally{await i?.terminate();await part.delete()}
 `),
  ).toBe(true);
}, 45000);

test("a process writes through on timeout and memory exits", async () => {
  expect(
    await runAt(
      "process",
      `
 const partition="last-process-write",part=isolator.partition(partition);
 const rows=[];await part.delete();
 try{
  for(const [reason,limits,src] of [["timeout",{taskTime:150},"while(true){}"],["memory",{memory:192<<20},"const xs=[];while(true)xs.push(new Array(8192).fill(xs.length))"]]){
   const i=await create({partition,storage:{local:true},limits});
   await i.evaluate("localStorage.k='"+reason+"';"+src).catch(()=>{});
   const exit=await i.exited;
   rows.push([exit.reason,exit.storageError??null,await part.local.get("k")]);
  }
  return rows
 }finally{await part.delete()}
 `,
      60000,
    ),
  ).toEqual([
    ["timeout", null, "timeout"],
    ["memory", null, "memory"],
  ]);
}, 75000);

const quotaCases = `
(async()=>{
 const open=(name,upgrade)=>new Promise((resolve,reject)=>{
  const r=indexedDB.open(name);r.onupgradeneeded=()=>upgrade?.(r.result);
  r.onsuccess=()=>resolve(r.result);r.onerror=()=>reject(r.error);
 });
 const denied=work=>work().then(()=>false,e=>e.name==='QuotaExceededError');
 const db=await open('test',db=>db.createObjectStore('r').createIndex('tags','tags',{multiEntry:true}));
 const keyLimit=await denied(async()=>{
   const tx=db.transaction("r","readwrite");
   try{tx.objectStore("r").add("v","漢".repeat(9<<20))}
   finally{tx.abort()}
 });
 const indexed=await denied(()=>new Promise((ok,fail)=>{
   const tx=db.transaction("r","readwrite");
   tx.oncomplete=()=>ok(false);tx.onabort=()=>fail(tx.error);
   tx.objectStore("r").put({tags:Array.from({length:400},(_,n)=>n)},"x".repeat(4096));
 }));
 const empty=await request(db.transaction('r').objectStore('r').count())===0;
 db.close();
 const schema=await denied(()=>open("schema",db=>{
   for(let n=0;n<80;n++)db.createObjectStore('s'.repeat(4096)+n);
 }));
 const absent=!(await indexedDB.databases()).some(x=>x.name==="schema");
 const many=await denied(async()=>{for(let n=0;n<32;n++)(await open("more"+n)).close()});
 return [keyLimit,indexed,empty,schema,absent,many];
})()`;

test.each(LEVELS)(
  "%s budgets index rows, schema and new database files",
  async (level) => {
    expect(
      await runAt(
        level,
        `
 const partition="db-limits",part=isolator.partition(partition),quota=256<<10;
 await part.delete();
 const i=await create({partition,storage:{indexedDB:{quota}}});
 try{
  await i.evaluate(${JSON.stringify(databaseSource)});
  const checks=await i.evaluate(${JSON.stringify(quotaCases)});
  return [...checks,(await part.usage()).indexedDB<=quota]
 }finally{await i.terminate();await part.delete()}
 `,
      ),
    ).toEqual([true, true, true, true, true, true, true]);
  },
  45000,
);

test.each(LEVELS)(
  "%s hides the IndexedDB folder from plugin errors",
  async (level) => {
    const id = "locked-" + level;
    const folder = String(await app.eval("__SK_TEST_STORAGE__.folder"));
    const key = Buffer.from(id).toString("hex");
    await run(`await isolator.partition("${id}").delete()`);
    try {
      mkdirSync(join(folder, "isolates", key, "idb", "lock"), { recursive: true });
      const result = await runAt(
        level,
        `
   const i=await create({partition:"${id}",storage:{indexedDB:true}});
   try{
    return await i.evaluate("new Promise(resolve=>{const r=indexedDB.open('db');r.onerror=()=>resolve([r.error.name,String(r.error),r.error.stack]);r.onsuccess=()=>resolve(null)})")
   }finally{await i.terminate()}`,
      );
      expect(result).not.toBeNull();
      expect(JSON.stringify(result)).not.toContain(key);
      expect(JSON.stringify(result)).not.toContain(JSON.stringify(folder).slice(1, -1));
    } finally {
      await run(`await isolator.partition("${id}").delete()`);
    }
  },
  45000,
);

test.each(LEVELS)(
  "%s reports the final local write failure and refuses unreadable data",
  async (level) => {
    const id = "write-failed-" + level;
    const dir = join(String(await app.eval("__SK_TEST_STORAGE__.folder")), "isolates", Buffer.from(id).toString("hex"));
    await run(`await isolator.partition("${id}").delete()`);
    try {
      await runAt(level, `globalThis.__skWriting=await create({partition:"${id}",storage:{local:true}})`);
      mkdirSync(join(dir, "localStorage.json"), { recursive: true });
      expect(
        await runAt(
          level,
          `
   const i=globalThis.__skWriting;
   try{await i.evaluate("localStorage.k='saved'")}finally{await i.terminate()}
   const part=isolator.partition("${id}");
   const failed=await part.clear().then(()=>false,()=>true);
   return [Boolean((await i.exited).storageError),failed,await part.local.get("k").then(()=>false,()=>true)]
  `,
        ),
      ).toEqual([true, true, true]);
    } finally {
      await run(
        `await globalThis.__skWriting?.terminate();delete globalThis.__skWriting;await isolator.partition("${id}").delete()`,
      );
    }
  },
  45000,
);

test.each(LEVELS)(
  "%s stores only Vary digests and applies the current grant to stale hits",
  async (level) => {
    let hits = 0;
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch() {
        return new Response(String(++hits), {
          headers: {
            "cache-control": "public,max-age=0,stale-while-revalidate=600",
            vary: "Authorization, Cookie",
            "set-cookie": "secret=network-only",
            etag: '"v1"',
          },
        });
      },
    });
    const id = "stale-" + level;
    const folder = String(await app.eval("__SK_TEST_STORAGE__.folder"));
    try {
      const result = await runAt(
        level,
        `
   const partition="${id}",part=isolator.partition(partition),root="http://127.0.0.1:${server.port}";
   await part.delete();
   const opts=pattern=>({partition,net:{fetch:[root+pattern],cache:true}});
   const source=(token,mode)=>"fetch('"+root+"/private',{mode:'same-origin',cache:'"+mode+"',headers:{Authorization:'"+token+"'}}).then(r=>r.text())";
   let i=await create(opts("/*"));
   try{
     const first=await i.evaluate(source("wide-secret","default"));
     // usage waits for the asynchronous cache writer.
     await part.usage();
     const hit=await i.evaluate(source("wide-secret","only-if-cached"));
     const miss=await i.evaluate(source("another","only-if-cached")).then(()=>false,()=>true);
     await i.terminate();
     i=await create(opts("/allowed/*"));
     return [first===hit,miss,await i.evaluate(source("wide-secret","default")).then(()=>false,()=>true),await i.evaluate(source("wide-secret","force-cache")).then(()=>false,()=>true)]
   }finally{await i.terminate()}
  `,
      );
      expect(result).toEqual([true, true, true, true]);
      expect(hits).toBe(1);
      const dir = join(folder, "..", "cache", "isolates", Buffer.from(id).toString("hex"), "http");
      const files = readdirSync(dir).filter((name) => name.endsWith(".e"));
      expect(files.length).toBeGreaterThan(0);
      for (const name of files) {
        const data = readFileSync(join(dir, name));
        expect(data.includes("wide-secret")).toBeFalse();
        expect(data.includes("network-only")).toBeFalse();
      }
    } finally {
      server.stop(true);
      await run(`await isolator.partition("${id}").delete()`);
    }
  },
  45000,
);

test("native buffers exhaust the helper budget with a full escaped area", async () => {
  // Windows can page in the entire helper executable on repeated launches and count it in the working set.
  const imageBytes = process.platform === "win32" ? statSync(app.child.spawnfile).size : 0;
  expect(
    await runAt(
      "process",
      `
    const partition="native-exit",part=isolator.partition(partition);
    await part.delete();
    const i=await create({partition,storage:{local:{quota:16<<20}},net:{fetch:["https://example.test/*"]},limits:{memory:${(128 << 20) + imageBytes}}});
    try{
      await i.evaluate("localStorage.k=String.fromCharCode(1).repeat((8<<20)-1);const block=new Uint8Array(512<<10);const blobs=[];while(true) blobs.push(new Blob([block]))").catch(()=>{});
      const exit=await i.exited;
      const value=await part.local.get("k");
      return [exit.reason,exit.storageError??null,value===String.fromCharCode(1).repeat((8<<20)-1)]
    }finally{await i.terminate();await part.delete()}
  `,
      60000,
    ),
  ).toEqual(["memory", null, true]);
}, 75000);

test("a large VM grant still bounds one transaction and releases its pages on abort", async () => {
  const program = `(async()=>{
    const r=indexedDB.open("tx");
    r.onupgradeneeded=()=>r.result.createObjectStore("r");
    const db=await request(r);
    const write=n=>new Promise((resolve,reject)=>{
      const tx=db.transaction("r","readwrite"),s=tx.objectStore("r");
      tx.oncomplete=()=>resolve(true);tx.onabort=()=>reject(tx.error);
      let i=0;
      const put=()=>{if(i<n)s.put(new Uint8Array(1<<20),i++).onsuccess=put};
      put();
    });
    const denied=await write(32).then(()=>false,e=>e.name==="QuotaExceededError");
    const count=await request(db.transaction("r").objectStore("r").count());
    return [denied,count,await write(1)];
  })()`;
  expect(
    await run(
      `
    const partition="bounded-tx",part=isolator.partition(partition);
    await part.delete();
    const i=await create({partition,storage:{indexedDB:{quota:1<<30}}});
    try{
      await i.evaluate(${JSON.stringify(databaseSource)});
      return await i.evaluate(${JSON.stringify(program)});
    }finally{await i.terminate();await part.delete()}
  `,
      60000,
    ),
  ).toEqual([true, 0, true]);
}, 75000);

test("the helper refuses oversized storage frames and remains available through handoff", async () => {
  expect(
    await runAt(
      "process",
      `
    const partition="pipe-bound",part=isolator.partition(partition);
    await part.delete();
    const starting=create({partition,storage:{local:true}});
    const during=part.local.get("k").then(v=>v==null,()=>true);
    const i=await starting;
    try{
      await i.evaluate("localStorage.k='before'");
      const refused=await part.local.set("k",String.fromCharCode(1).repeat(12<<20)).then(()=>false,()=>true);
      const old=await i.evaluate("localStorage.k");
      const stopping=i.terminate();
      const landed=await part.local.set("k","after").then(()=>true,()=>false);
      await stopping;
      return [await during,refused,old,(await part.local.get("k"))===(landed?"after":"before")];
    }finally{await i.terminate();await part.delete()}
  `,
      60000,
    ),
  ).toEqual([true, true, "before", true]);
}, 75000);

test("quit flushes every live partition before the app exits", async () => {
  const host = await launch({
    app: "packages/test/apps/isolator/src/main.ts",
    label: "isolator-quit",
    env: { SK_APP_NAME: "sk-quit-" + process.pid },
  });
  const root = String(await host.eval("__SK_TEST_STORAGE__.folder"));
  try {
    for (const level of LEVELS) {
      await runAt(
        level,
        `
        const id="quit-${level}";
        await isolator.partition(id).delete();
        const i=await create({partition:id,storage:{local:true}});
        globalThis[id]=i;
        await i.evaluate("localStorage.last='done'");
        return true;
      `,
        30000,
        host,
      );
    }
    const start = performance.now();
    void host.eval("__SK_TEST_QUIT__();1").catch(() => {});
    while (host.child.exitCode === null && performance.now() - start < 10000) await Bun.sleep(5);
    expect(host.child.exitCode).toBe(0);
    for (const level of LEVELS) {
      const key = Buffer.from("quit-" + level).toString("hex");
      const data = JSON.parse(readFileSync(join(root, "isolates", key, "localStorage.json"), "utf8")) as {
        entries: [string, string][];
      };
      expect(data.entries).toContainEqual(["last", "done"]);
    }
  } finally {
    await host.close();
  }
}, 45000);

describe("realm", () => {
  const realm = (source: string, timeout?: number) => runAt("realm", source, timeout);

  test("plugin values reach the app only as fresh app values, read inside the plugin", async () => {
    expect(
      await realm(`
      const i=await create({limits:{taskTime:200}});
      try {
        i.define("values", \`
          export const thenable = () => ({ then(resolve) { resolve({ from: "then" }) } });
          export const getter = () => ({ get value() { return 7 } });
          export const proxy = () => new Proxy({}, {});
          export class Species extends Array { static get [Symbol.species]() { throw Error("species") } }
          export const species = () => Species.from([1, 2]);
          export async function* iterate() { yield 1 }
          export const rejected = () => Promise.reject(new RangeError("plugin"));
          export const looping = () => ({ get value() { for (;;) {} } });
        \`);
        const m=await i.import("values"), rows=[];
        const app=v=>v!==null&&typeof v==="object"&&(Object.getPrototypeOf(v)===Object.prototype||Object.getPrototypeOf(v)===Array.prototype);
        const t=await m.call("thenable"); rows.push(t.from,app(t));
        const g=await m.call("getter"); rows.push(g.value,app(g),Object.getOwnPropertyDescriptor(g,"value").get===undefined);
        rows.push(await m.call("proxy").catch(e=>e.name));
        const s=await m.call("species"); rows.push(Array.isArray(s)&&app(s),s.join());
        rows.push(await m.call("iterate").catch(e=>e.name));
        const r=await m.call("rejected").catch(e=>e); rows.push(r.name,r.message,r instanceof Error);
        const errors=[]; i.onerror=e=>errors.push(e.message);
        await i.evaluate("setTimeout(()=>{throw new TypeError('late')},0);0");
        await new Promise(ok=>setTimeout(ok,50));
        rows.push(errors.some(m=>m.includes("late")));
        rows.push(await m.call("looping").catch(e=>e.code),(await i.exited).reason);
        return rows;
      } finally { await i.terminate(); }
    `),
    ).toEqual([
      "then",
      true,
      7,
      true,
      true,
      "DataCloneError",
      true,
      "1,2",
      "DataCloneError",
      "RangeError",
      "plugin",
      true,
      true,
      "timeout",
      "timeout",
    ]);
  });

  test("each realm drains its own microtasks and its timers stop with it", async () => {
    expect(
      await realm(`
      const a=await create({}), b=await create({});
      try {
        await a.evaluate("globalThis.n=0; let p=Promise.resolve(); for(let k=0;k<1000;k++) p=p.then(()=>n++); 0");
        const order=[]; Promise.resolve().then(()=>order.push("app"));
        await b.evaluate("globalThis.m=0; queueMicrotask(()=>m++); 0");
        order.push(await a.evaluate("n"),await b.evaluate("m"));
        let ticks=0; b.onmessage=()=>ticks++;
        await b.evaluate("setInterval(()=>postMessage(1),5);0");
        await new Promise(ok=>setTimeout(ok,60));
        await b.terminate();
        const at=ticks; await new Promise(ok=>setTimeout(ok,60));
        return [order,at>0,ticks===at,b.state,await a.evaluate("n")];
      } finally { await a.terminate(); await b.terminate(); }
    `),
    ).toEqual([["app", 1000, 1], true, true, "closed", 1000]);
  });

  test("a task always has a time limit, finalization callbacks included, and the app goes on", async () => {
    expect(
      await realm(
        `
      const rows=[];
      let i=await create({});
      const started=performance.now(); rows.push(await i.evaluate("for(;;){}").catch(e=>e.code),(await i.exited).reason);
      rows.push(performance.now()-started<5000);
      i=await create({limits:{taskTime:100}});
      await i.evaluate("globalThis.r=new FinalizationRegistry(()=>{for(;;){}}); (()=>{for(let k=0;k<2000;k++) r.register({},k)})(); 0");
      const garbage=await create({});
      try {
        for(let k=0;k<200&&i.state==="running";k++){
          await garbage.evaluate("for(let k=0;k<20000;k++) new Array(64); 0");
          await new Promise(ok=>setTimeout(ok,10));
        }
      } finally { await garbage.terminate(); }
      rows.push((await i.exited).reason);
      i=await create({});
      try {
        rows.push(await i.evaluate("try { Atomics.wait(new Int32Array(1),0,0,10); 'waited' } catch (e) { e.name }"));
      } finally { await i.terminate(); }
      rows.push(await Promise.resolve(6*7));
      return rows;
    `,
        60_000,
      ),
    ).toEqual(["timeout", "timeout", true, "timeout", "TypeError", 42]);
  }, 70_000);

  test("realms on the app's thread keep their own network grants", async () => {
    const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: (r) => new Response(new URL(r.url).pathname) });
    try {
      const origin = `http://127.0.0.1:${server.port}`;
      expect(
        await realm(`
        const a=await create({net:{fetch:["${origin}/a/*"]}}), b=await create({net:{fetch:["${origin}/b/*"]}});
        try {
          const get=(i,p)=>i.evaluate("fetch('${origin}"+p+"').then(r=>r.text(),e=>e.name)");
          return [await get(a,"/a/1"),await get(a,"/b/1"),await get(b,"/b/1"),await get(b,"/a/1"),await (await fetch("${origin}/c")).text()];
        } finally { await a.terminate(); await b.terminate(); }
      `),
      ).toEqual(["/a/1", "TypeError", "/b/1", "TypeError", "/c"]);
    } finally {
      server.stop(true);
    }
  });

  test("ended realms free their places and state", async () => {
    expect(
      await realm(
        `
        let made=0;
        for (let k=0;k<300;k++) {
          const i=await create({modules:["skathi:binary"]});
          await i.evaluate("setTimeout(()=>{},60000); new Promise(()=>{}); 0");
          made++;
          if (k%2) await i.terminate(); else await i.evaluate("close()").catch(()=>{});
          await i.exited;
        }
        return [made,isolator.list().length];
      `,
        120_000,
      ),
    ).toEqual([300, 0]);
  }, 130_000);
});

describe("shared pools", () => {
  // Earlier tests reload the app, which drops the checks with the rest of its globals.
  const source = readFileSync(join(import.meta.dir, "../apps/isolator/shared.js"), "utf8") + ';"loaded"';
  const pools = async (level: Level, check: string, extra = "") => {
    await app.eval(source);
    return runAt(
      level,
      `return await sharedPools.${check}({ create, SharedPool: __SK_TEST_ISOLATION__.SharedPool, gc: () => __SK_TEST_GC__.collect() }${extra})`,
      60_000,
    );
  };

  for (const level of ["vm", "realm"] as const) {
    test(`${level}: slots round-trip every byte and handing one over empties its views`, async () => {
      expect(await runAt(level, `return isolator.supports(${JSON.stringify(level)}).shared`)).toBe(true);
      expect(await pools(level, "roundTrips")).toBe(true);
      expect(await pools(level, "detach")).toBe(true);
    }, 70_000);

    test(`${level}: waits leave the app running and aborts take nothing`, async () => {
      expect(await pools(level, "waiting")).toBe(true);
      expect(await pools(level, "receiveOrder")).toBe(true);
    }, 70_000);

    test(`${level}: an ended isolate gives its slots back`, async () => {
      expect(await pools(level, "exit")).toBe("terminated");
      expect(await pools(level, "exit", `, "close"`)).toBe("closed");
    }, 70_000);

    test(`${level}: close reaches both sides and grants are checked`, async () => {
      expect(await pools(level, "close")).toBe(true);
      expect(await pools(level, "grants")).toBe(true);
      expect(await pools(level, "reentrant")).toBe(true);
    }, 70_000);
  }

  test("vm: collected slots come back and leases stay out of the heap limit", async () => {
    expect(await pools("vm", "collected")).toBe(true);
    expect(await pools("vm", "collectedInIsolate")).toBe(true);
    expect(await pools("vm", "heapLimit")).toBe(true);
  }, 70_000);

  test("process: pools are unsupported", async () => {
    expect(
      await runAt(
        "process",
        `const { SharedPool } = __SK_TEST_ISOLATION__;
        const frames = new SharedPool({ slots: 1, slotSize: 4096 });
        try { return [isolator.supports("process").shared, await create({ shared: { frames } }).then(i => i.terminate(), e => e.code)] }
        finally { frames.close() }`,
      ),
    ).toEqual([false, "unsupported"]);
  }, 30_000);
});
sqlite.each(LEVELS)(
  "%s limits SQLite to memory and the isolate's own grant",
  async (level) => {
    const data = String(await app.eval("__SK_TEST_FILES__.dirs.data"));
    mkdirSync(data, { recursive: true });
    const root = mkdtempSync(join(data, "sqlite-"));
    try {
      const allowed = join(root, "allowed");
      mkdirSync(allowed);
      const result = await runAt(
        level,
        `
      const root=${JSON.stringify(root.replaceAll("\\", "/"))};
      const isolate=await create({modules:["skathi:sqlite"],fs:{write:[root+"/allowed"]}});
      try{
        isolate.define("db",\`import {Database, SQL} from 'skathi:sqlite';
          export async function go(root){
            const memory=new Database();
            const file=new Database(root+"/allowed/test.db");
            const denied=root+"/other.db";
            const err=f=>{try{f()}catch(e){return e.code||e.name}};
            const out=[memory.query("select 42 n").get().n,file.readonly,err(()=>new Database(denied)),
              err(()=>memory.run("attach ? as remote",denied)),err(()=>memory.run("vacuum into ?",denied)),err(()=>new Database("relative.db"))];
            memory.close();file.close();
            const sql=new SQL(root+"/allowed/test.db");
            const mem=new SQL();
            const blocked=new SQL(denied);
            out.push((await mem.unsafe("select 43 n"))[0].n);
            try{await blocked.unsafe("select 1")}catch(e){out.push(e.code)}
            try{await mem.unsafe("attach ? as remote",[denied])}catch(e){out.push(e.code)}
            await blocked.close();await mem.close();
            await sql.unsafe("create table t(x)");
            await sql.unsafe("begin immediate");
            await sql.unsafe("insert into t values(1)");
            sql.unsafe("with recursive c(x) as (values(0) union all select x+1 from c) select sum(x) from c").execute();
            sql.unsafe("insert into t values(2)").execute();
            return out;
          }\`);
        const result=await (await isolate.import("db")).call("go",root);
        await isolate.terminate();
        const reader=await create({modules:["skathi:sqlite"],fs:{write:[root+"/allowed"]}});
        try{
          reader.define("check",\`import {SQL} from 'skathi:sqlite';
            export async function check(path){
              const sql=new SQL(path);
              await sql.unsafe("insert into t values(3)");
              const count=(await sql.unsafe("select count(*) n from t"))[0].n;
              await sql.close();
              return count;
            }\`);
          result.push(await (await reader.import("check")).call("check",root+"/allowed/test.db"));
          return result;
        }finally{await reader.terminate()}
      }finally{await isolate.terminate()}
    `,
      );
      expect(result).toEqual([
        42,
        false,
        "EFORBIDDEN",
        "SQLITE_PERM",
        "SQLITE_PERM",
        "TypeError",
        43,
        "EFORBIDDEN",
        "SQLITE_PERM",
        1,
      ]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
  30000,
);
