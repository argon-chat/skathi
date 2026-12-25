import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { lookup, sourceName, trimSymbols } from "../cli/breakpad";
import { groupManifest, sha256, type HostManifestEntry } from "../cli/host-fetch";
import { parseReport, symbolicate } from "../cli/symbolicate";
import { encodeMappings } from "../sourcemap";

const HOST_ID = "0123456789ABCDEF0123456789ABCDEF1";
const VERSION = "9.9.8-test";
const encode = (s: string) => new TextEncoder().encode(s);

const SYM = `MODULE windows x86_64 ${HOST_ID} sk_app.pdb
FILE 0 \\\\?\\D:\\a\\skathi\\skathi\\crates\\sk-app\\src\\js.rs
FILE 1 C:\\Users\\ci\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\image-0.25.1\\src\\lib.rs
FILE 2 /rustc/17067e9ac6d7e/library\\core\\src\\cell.rs
INLINE_ORIGIN 0 core::cell::RefCell::borrow_mut
INLINE_ORIGIN 1 sk_app::js::state
FUNC 1000 40 0 std::panicking::begin_panic_handler
1000 40 10 2
FUNC 2000 100 0 sk_app::js::call(u32, u32)
INLINE 0 30 0 1 2010 20
INLINE 1 12 0 0 2018 8
2000 10 28 0
2010 8 11 0
2018 8 1050 2
2020 e0 31 0
FUNC m 2100 20 0 image::folded
2100 20 90 1
PUBLIC 3000 0 rjs_call
PUBLIC m 4000 0 rjs_next
STACK CFI INIT 2000 100 .cfa: $rsp 8 +
STACK CFI 2004 .cfa: $rsp 16 +
`;

describe("symbol files", () => {
  const file = trimSymbols(encode(SYM), "D:\\a\\skathi\\skathi");

  test("an address inside two inlined calls names all three functions, each where it is", () => {
    expect(lookup(file, [0x201a]).get(0x201a)).toEqual([
      { name: "core::cell::RefCell::borrow_mut", file: "library/core/src/cell.rs", line: 1050, inlined: true },
      { name: "sk_app::js::state", file: "crates/sk-app/src/js.rs", line: 12, inlined: true },
      { name: "sk_app::js::call(u32, u32)", file: "crates/sk-app/src/js.rs", line: 30 },
    ]);
  });

  test("the ends of functions and what only an export covers", () => {
    const places = lookup(file, [0x20ff, 0x2100, 0x2120, 0x3fff, 0x4000, 0x500]);
    expect(places.get(0x20ff)).toEqual([
      { name: "sk_app::js::call(u32, u32)", file: "crates/sk-app/src/js.rs", line: 31 },
    ]);
    expect(places.get(0x2100)).toEqual([{ name: "image::folded" }]);
    expect(places.has(0x2120)).toBe(false);
    expect(places.get(0x3fff)).toEqual([{ name: "rjs_call", near: true }]);
    expect(places.get(0x4000)).toEqual([{ name: "rjs_next", near: true }]);
    expect(places.has(0x500)).toBe(false);
    // Past the end of a function that comes after the export.
    const later = encode("PUBLIC 1000 0 exported\nFUNC 2000 10 0 between\n");
    expect([...lookup(later, [0x1fff, 0x2010]).keys()]).toEqual([0x1fff]);
  });

  test("what is kept names no folder of the build machine and no unwind record", () => {
    const text = new TextDecoder().decode(file);
    expect(text).not.toMatch(/STACK|Users|D:/);
    expect(text).toContain("FUNC 2000 100 0 sk_app::js::call(u32, u32)\n");
  });

  test.each([
    [
      "D:\\a\\skathi",
      "d:\\a\\skathi\\vendor\\redjs\\redjs\\src\\web.rs",
      "C:\\cargo\\git\\checkouts\\dep-1\\a1\\crates\\x.rs",
    ],
    [
      "/Users/runner/work/skathi",
      "/Users/runner/work/skathi/vendor/redjs/redjs/src/web.rs",
      "/Users/runner/crates/x.rs",
    ],
    ["/home/runner/skathi", "vendor/redjs/redjs/src/web.rs", "/home/runner/skathi/target/release/build/x.rs"],
  ])("under %s only functions with code of this repository keep their lines", (checkout, ours, dependency) => {
    const text = `MODULE Linux x86_64 ${HOST_ID} sk-app
FILE 0 ${ours}
FILE 1 ${dependency}
FILE 2 /rustc/1/library/core/src/cell.rs
FILE 3 /usr/include/unused.h
INLINE_ORIGIN 0 borrow
INLINE_ORIGIN 1 only_in_the_dependency
FUNC 1000 20 0 ours
INLINE 0 7 0 0 1010 10
1000 10 5 0
1010 10 90 2
FUNC 2000 20 0 dependency
INLINE 0 8 1 1 2010 10
2000 20 9 1
FUNC 3000 20 0 calls_from_ours_inlined
INLINE 0 7 0 0 3000 20
3000 20 90 2
PUBLIC 4000 0 exported
`;
    const kept = new TextDecoder().decode(trimSymbols(encode(text), checkout));
    expect(kept).toBe(`MODULE Linux x86_64 ${HOST_ID} sk-app
FILE 0 vendor/redjs/redjs/src/web.rs
FILE 2 library/core/src/cell.rs
INLINE_ORIGIN 0 borrow
FUNC 1000 20 0 ours
INLINE 0 7 0 0 1010 10
1000 10 5 0
1010 10 90 2
FUNC 2000 20 0 dependency
FUNC 3000 20 0 calls_from_ours_inlined
INLINE 0 7 0 0 3000 20
3000 20 90 2
PUBLIC 4000 0 exported
`);
    expect(() => trimSymbols(encode(text.replace(ours, dependency)), checkout)).toThrow();
  });

  test("a path of neither the checkout nor a crate loses its first folders", () => {
    expect(sourceName("/home/ann/work/engine/Source/JavaScriptCore/runtime/VM.cpp", "/src")).toBe(
      "JavaScriptCore/runtime/VM.cpp",
    );
    expect(sourceName("crates/a.rs", "/src")).toBe("crates/a.rs");
  });
});

const report = (more: Partial<Record<"host" | "build" | "cause" | "stack" | "js" | "modules", string>> = {}) =>
  [
    "Skathi crash report 1",
    "App: Hello 1.0.0",
    more.host ?? `Host: Skathi ${VERSION} windows x86_64 aot-nojit`,
    `Build: ${more.build ?? "b1"}`,
    "Time: 2026-12-22 11:07:55 UTC",
    more.cause ?? "Panic: already borrowed\nAt: crates/sk-app/src/js.rs:12:5",
    "",
    "Native stack:",
    more.stack ??
      "  0 Hello.exe+0x1010\n  1 Hello.exe+0x201b\n  2 (generated code)\n  3 Hello.exe+0x2100\n  4 KERNEL32.DLL+0x2ee53",
    "",
    "Modules:",
    more.modules ?? `  Hello.exe ${HOST_ID}\n  KERNEL32.DLL 145B841242AE7B574F1181A089C557191`,
    ...(more.js ? ["", "JavaScript stack:", more.js] : []),
    "",
  ].join("\n");

describe("sk symbolicate", () => {
  const symbols = trimSymbols(encode(SYM), "D:\\a\\skathi\\skathi");
  let manifest: object = {};
  let requests: string[] = [];
  const server = Bun.serve({
    port: 0,
    fetch(req) {
      const { pathname, origin } = new URL(req.url);
      requests.push(pathname);
      const assets: Record<string, Uint8Array<ArrayBuffer>> = {
        "hosts.json": encode(JSON.stringify(manifest)),
        "host.sym.zst": new Uint8Array(Bun.zstdCompressSync(symbols)),
      };
      if (pathname === `/repos/o/r/releases/tags/v${VERSION}`) {
        return Response.json({
          assets: Object.entries(assets).map(([name, b]) => ({ name, size: b.length, url: `${origin}/${name}` })),
        });
      }
      const found = assets[pathname.slice(1)];
      return found ? new Response(found) : new Response("no", { status: 404 });
    },
  });
  const host = (extra: object): HostManifestEntry => ({
    platform: "windows",
    arch: "x64",
    variant: "aot-nojit",
    file: "host.exe.gz",
    sha256: "",
    size: 1,
    info: {
      mode: "prod",
      skathi: VERSION,
      crate: "0.1.0",
      variant: "aot-nojit",
      devtools: false,
      features: ["prod"],
      jscPin: "pin",
      payloadFormat: 1,
      profile: "release",
    },
    ...extra,
  });
  const withSymbols = { file: "host.sym.zst", sha256: sha256(symbols), size: symbols.length, debugId: HOST_ID };

  const saved: Record<string, string | undefined> = {};
  let dir: string;
  beforeAll(() => {
    for (const name of ["SK_HOST_API", "SK_HOST_REPO", "LOCALAPPDATA", "XDG_CACHE_HOME", "HOME"])
      saved[name] = process.env[name];
  });
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "sk-symbolicate-"));
    process.env.SK_HOST_API = server.url.origin;
    process.env.SK_HOST_REPO = "o/r";
    for (const name of ["LOCALAPPDATA", "XDG_CACHE_HOME", "HOME"]) process.env[name] = dir;
    requests = [];
    manifest = groupManifest(VERSION, [host({ symbols: withSymbols })], []);
  });
  afterAll(() => {
    for (const [name, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    void server.stop(true);
    rmSync(dir, { recursive: true, force: true });
  });

  test("the release's symbols name the frames after the panic's own, and are downloaded once", async () => {
    const text = await symbolicate(report());
    const stack = text.slice(text.indexOf("Native stack:\n"));
    expect(stack).toBe(`Native stack:
  1 core::cell::RefCell::borrow_mut (inlined) at library/core/src/cell.rs:1050
  1 sk_app::js::state (inlined) at crates/sk-app/src/js.rs:12
  1 sk_app::js::call(u32, u32) at crates/sk-app/src/js.rs:30
  2 (generated code)
  3 sk_app::js::call(u32, u32) at crates/sk-app/src/js.rs:31
  4 KERNEL32.DLL+0x2ee53
`);
    requests = [];
    expect(await symbolicate(report())).toBe(text);
    expect(requests).toEqual([]);
  });

  test("a fault keeps its first frame, at the address itself", async () => {
    const text = await symbolicate(report({ cause: "Fault: SIGSEGV at 0x8", stack: "  0 Hello.exe+0x2100" }));
    expect(text).toContain("  0 image::folded\n");
  });

  test("a release without symbols and a host no release has are told apart, and keep their offsets", async () => {
    manifest = groupManifest(VERSION, [host({})], []);
    const none = await symbolicate(report());
    expect(none).toContain("  1 Hello.exe+0x201b\n");
    manifest = groupManifest(VERSION, [host({ symbols: { ...withSymbols, debugId: "F".repeat(33) } })], []);
    const unknown = await symbolicate(report());
    expect(unknown).toContain("  1 Hello.exe+0x201b\n");
    const note = (text: string) => text.slice(text.indexOf("note: "));
    expect(note(none)).not.toBe(note(unknown));
  });

  test("a version that is a path asks no release", async () => {
    for (const version of ["0.1/../../../../../evil/repo/releases/latest", "..", "1.0.0-../x", "1.0.0?x"]) {
      const text = await symbolicate(report({ host: `Host: Skathi ${version} windows x86_64 aot-nojit` }));
      expect(text).toContain("  1 Hello.exe+0x201b\n");
    }
    expect(requests).toEqual([]);
  });

  test("a symbol file of one's own needs no release", async () => {
    writeFileSync(join(dir, "host.sym"), symbols);
    const text = await symbolicate(report({ host: "Host: Skathi 0.0.1 linux x86_64 standard" }), {
      symbols: [join(dir, "host.sym")],
    });
    expect(text).toContain("sk_app::js::call");
    expect(requests).toEqual([]);
  });

  const JOBS_URL = "app://redjs/_vn/fs/1/jobs.js";
  const appSymbols = (build: string) => {
    const folder = join(dir, "symbols");
    mkdirSync(folder, { recursive: true });
    const map = {
      version: 3,
      sources: ["src/App.vue"],
      mappings: encodeMappings([
        [
          [0, 0, 4, 2],
          [10, 0, 7, 0],
        ],
        [[0, 0, 20, 0]],
      ]),
    };
    writeFileSync(join(folder, "app.prod.js.map"), JSON.stringify(map));
    const jobs = { version: 3, sources: ["src/jobs.ts"], mappings: encodeMappings([[[0, 0, 2, 0]]]) };
    mkdirSync(join(folder, "app.workers", "1"), { recursive: true });
    writeFileSync(join(folder, "app.workers", "1", "jobs.js.map"), JSON.stringify(jobs));
    writeFileSync(
      join(folder, "app.image.symbols"),
      "F\t4096\t64\t39\t1\tsave\nC\t4116\t38\t11\tinner\nC\t4116\t39\t1\tsave\nF\t4160\t16\t2\t1\tprelude\n",
    );
    writeFileSync(
      join(folder, "manifest.json"),
      JSON.stringify({
        schema: "skathi.symbols",
        version: 1,
        app: { name: "Hello", version: "1.0.0", build },
        files: [
          { path: "app.prod.js", url: "sk://app.prod.js", sourceMap: "app.prod.js.map" },
          { path: "app.workers/1/jobs.js", url: JOBS_URL, sourceMap: "app.workers/1/jobs.js.map" },
        ],
        image: { path: "app.image.symbols", module: "app.image.dll", address: 0x1000, lineOffset: 37 },
      }),
    );
    return folder;
  };

  test("the app's own lines, in its script and in its native image", async () => {
    const text = await symbolicate(
      report({
        js: "  (the app's script starts after line 37)\n  save@./native-input.js:38:11\n  @sk://app.prod.js:2:1\n  forEach@[native code]\n  boot@./native-input.js:12:3\n  weigh@app://redjs/_vn/fs/1/jobs.js:1:4",
        stack: "  0 Hello.exe+0x1010\n  1 app.image.dll+0x2014\n  2 app.image.dll+0x2042",
      }),
      { symbols: [appSymbols("b1")] },
    );
    expect(text).toContain(`  1 inner (inlined) at src/App.vue:8:1
  1 save at src/App.vue:21:1
  2 prelude
`);
    expect(text.slice(text.indexOf("JavaScript stack:"))).toBe(`JavaScript stack:
  save at src/App.vue:8:1
  (anonymous) at src/App.vue:21:1
  forEach@[native code]
  boot@./native-input.js:12:3
  weigh at src/jobs.ts:3:1
`);
  });

  test("the symbols of another build are refused, not misapplied", async () => {
    const text = await symbolicate(report({ js: "  save@sk://app.prod.js:1:11" }), { symbols: [appSymbols("b2")] });
    expect(text).not.toContain("App.vue");
  });
});

test("escape sequences of a report do not reach the terminal", async () => {
  const text = await symbolicate(
    report({
      cause: "Panic: \x1b[31mred\x1b]0;title\x07\x9b2J",
      stack: "",
      js: "  a\x1b[2J@b:1:1",
    }),
  );
  expect(text).not.toMatch(/(?!\n)\p{Cc}/u);
});

test("a message of several lines does not end the head of a report", () => {
  const parsed = parseReport(report({ cause: "Panic: left\n  right\n  \nAt: a.rs:1:1" }));
  expect(parsed.frames).toHaveLength(5);
  expect(parsed.modules.get("Hello.exe")).toBe(HOST_ID);
  expect(() => parseReport("[crash] unhandled exception")).toThrow();
});
