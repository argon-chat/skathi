import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCheck } from "../check";

test("SK2011 follows the worker and worklet bundles, including aliases and nested scripts", async () => {
  const root = mkdtempSync(join(tmpdir(), "sk-check-scripts-"));
  const src = join(root, "src");
  try {
    mkdirSync(src);
    writeFileSync(
      join(root, "sk.config.json"),
      JSON.stringify({ name: "script-test", version: "1.0.0", check: { allow: { SK2011: ["src/**"] } } }),
    );
    writeFileSync(
      join(src, "main.ts"),
      `import WorkerFactory from "./worker.ts?worker";
import url from "./worker.ts?worker&url";
import tone from "./tone.ts?worklet";
const W = globalThis.Worker;
const context = new AudioContext();
const { audioWorklet: audio } = context;
const workerUrl = url;
const workletUrl = tone;
new WorkerFactory();
new W(workerUrl);
audio.addModule(workletUrl);
new Worker(new URL("./worker.ts", import.meta.url).toString());
context.audioWorklet.addModule(new URL("./tone.ts", import.meta.url).href);
new W(new URL("./worker.ts", import.meta.url));
new Worker(new URL("./missing.js", import.meta.url));
new Worker(new URL("https://example.org/worker.js", import.meta.url));
new Worker(tone);
context.audioWorklet.addModule(url);
audio.addModule("/late.js");
context["audioWorklet"]["addModule"]("/other.js");
Reflect.construct(Worker, ["/reflected.js"]);
Reflect.construct(Worker, [url]);
const local = { addModule(name: string) { console.log(name); } };
local.addModule("unrelated");
function shadow(Worker: typeof W) { new Worker("/local.js"); }
shadow(class {} as typeof W);`,
    );
    writeFileSync(
      join(src, "worker.ts"),
      `const load = self.importScripts;
load("./child.js");
importScripts();
importScripts.call(self, "./lib.js");
Reflect.apply(importScripts, self, []);
function local(importScripts: (src: string) => void) { importScripts("local"); }
local(console.log);`,
    );
    writeFileSync(join(src, "tone.ts"), 'new Worker("/unbundled.js");\n');
    const check = (aot: boolean) => runCheck({ target: root, aot, deps: false, toolVersion: "test" });
    const report = await check(true);
    expect(report.diagnostics.filter((d) => d.code !== "SK2011" && d.severity === "error")).toEqual([]);
    expect(report.diagnostics.filter((d) => d.code === "SK2011").map((d) => [d.file, d.range.start])).toEqual([
      ["src/main.ts", { line: 13, character: 6 }],
      ["src/main.ts", { line: 14, character: 11 }],
      ["src/main.ts", { line: 15, character: 11 }],
      ["src/main.ts", { line: 16, character: 11 }],
      ["src/main.ts", { line: 17, character: 31 }],
      ["src/main.ts", { line: 18, character: 16 }],
      ["src/main.ts", { line: 19, character: 37 }],
      ["src/main.ts", { line: 20, character: 27 }],
      ["src/tone.ts", { line: 0, character: 11 }],
      ["src/worker.ts", { line: 1, character: 0 }],
      ["src/worker.ts", { line: 3, character: 0 }],
    ]);
    expect(report.summary.errors).toBe(11);
    expect((await check(false)).diagnostics.some((d) => d.code === "SK2011")).toBe(false);
  } finally {
    rmSync(root, { force: true, recursive: true });
  }
}, 60_000);
