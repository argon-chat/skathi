// `sk dev`: when the host starts, what an edit to a shader's module rebuilds, and output deleted under it. Runs the
// real command and the real builder; the host is a program that prints what it was started on.

import { afterAll, describe, expect, test } from "bun:test";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { resolveCompiler } from "../effects/redslangc";
import { watchFolder } from "../effects/watch";

const PKG_DIR = join(import.meta.dir, "..");
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
const tools = mkdtempSync(join(tmpdir(), "sk-dev-loop-"));
const dirs = [tools];

/** A running command, its output read line by line. */
class Run {
  private text = "";
  private at = 0;
  private wake = () => {};
  readonly proc: Bun.Subprocess<"ignore", "pipe", "pipe">;
  private readonly streams: Promise<void>[];

  constructor(args: string[], env: Record<string, string> = {}) {
    this.proc = Bun.spawn([process.execPath, ...args], {
      cwd: PKG_DIR,
      stdin: "ignore",
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, NO_COLOR: "1", SK_OWNER_PID: String(process.pid), ...env },
    });
    this.streams = [this.proc.stdout, this.proc.stderr].map((stream) => this.read(stream));
    runs.push(this);
  }

  private async read(stream: ReadableStream<Uint8Array>) {
    const decoder = new TextDecoder();
    for await (const chunk of stream) {
      this.text += decoder.decode(chunk, { stream: true });
      this.wake();
    }
  }

  /** The next output that matches, after what earlier calls matched. */
  async next(pattern: RegExp): Promise<string> {
    for (;;) {
      const match = pattern.exec(this.text.slice(this.at));
      if (match) {
        this.at += match.index + match[0].length;
        return match[0];
      }
      if (this.proc.exitCode !== null) throw new Error(`exited with ${this.proc.exitCode}:\n${this.text}`);
      await Promise.race([new Promise<void>((done) => (this.wake = done)), this.proc.exited]);
    }
  }

  get output() {
    return this.text;
  }

  /** Resolves when the processes it started, which share its output, are gone too. */
  async stop() {
    this.proc.kill();
    await Promise.all([this.proc.exited, ...this.streams]);
  }
}
const runs: Run[] = [];
const killRuns = () => {
  for (const run of runs) run.proc.kill();
};
process.on("exit", killRuns);
afterAll(async () => {
  await Promise.all(runs.map((run) => run.stop()));
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
});

/** Compiles `source` into a program of its own: \`sk dev\` and the shader compiler are started by path. */
function program(name: string, source: string): string {
  const script = join(tools, `${name}.ts`);
  const exe = join(tools, process.platform === "win32" ? `${name}.exe` : name);
  writeFileSync(script, source);
  const r = Bun.spawnSync([process.execPath, "build", "--compile", script, "--outfile", exe]);
  if (r.exitCode !== 0) throw new Error(r.stderr.toString());
  return exe;
}

test("compiler servers frame concurrent requests, isolate failures and let the caller exit", () => {
  const compiler = program(
    "fake-compiler",
    `
import { writeSync } from "node:fs";
if (process.argv[2] === "--version") {
  console.log("redslangc 0.9.0 (Slang 2026.23.1)");
  process.exit(0);
}
if (process.argv[2] !== "--serve") process.exit(2);
let bytes = Buffer.alloc(0);
for await (const chunk of Bun.stdin.stream()) {
  bytes = Buffer.concat([bytes,chunk]);
  if (bytes.length < 4 || bytes.length < 4 + bytes.readUInt32LE()) continue;
  const request = JSON.parse(bytes.toString("utf8",4));
  bytes = Buffer.alloc(0);
  if (request.crash) process.exit(3);
  const out = request.fail
    ? {ok:false,error:{code:request.fail,message:"test failure"}}
    : {ok:true,pid:process.pid,id:request.id,dxc:request.dxc};
  const json = Buffer.from(JSON.stringify(out));
  const size = Buffer.alloc(4);
  size.writeUInt32LE(json.length);
  writeSync(1,size.subarray(0,2));
  if (request.truncate) process.exit(1);
  await Bun.sleep(5);
  writeSync(1,size.subarray(2));
  process.stdout.write(json);
}
`,
  );
  const result = Bun.spawnSync([process.execPath, "test/compiler-client.ts", compiler], {
    cwd: PKG_DIR,
    timeout: 30_000,
    windowsHide: true,
  });
  if (result.exitCode !== 0) throw new Error(result.stderr.toString() || "compiler client did not exit");
  expect(result.stdout.toString().trim()).toBe("done");
}, 60_000);

/** An app in the checkout, where vue and svelte resolve. */
function app(files: Record<string, string>) {
  const root = mkdtempSync(join(import.meta.dir, "fixtures", "dev-loop-"));
  dirs.push(root);
  const dist = join(root, "dist", ".sk-dev");
  const put = (path: string, text: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  for (const [path, text] of Object.entries({ "package.json": '{"name":"dev-loop","private":true}', ...files }))
    put(path, text);
  const id = (path: string) => `packages/cli/test/fixtures/${root.split(/[\\/]/).pop()}/${path}`;
  const script = (path: string) => readFileSync(join(dist, "modules", `${id(path).split("/").join("__")}.js`), "utf8");
  const changes = () =>
    JSON.parse(readFileSync(join(dist, "changes.json"), "utf8")) as {
      rev: number;
      history: { id: string; kind: string; rev: number }[];
    };
  return { root, dist, put, id, script, changes, entry: join(root, "src/main.ts") };
}

const watching = async (f: ReturnType<typeof app>, env?: Record<string, string>) => {
  mkdirSync(f.dist, { recursive: true });
  const run = new Run(["build.ts", f.entry, f.dist, "--watch"], env);
  await run.next(/watching /);
  return run;
};

const kernel = (imports: string, value: string) =>
  `import sk.gpu;\n${imports}\nstruct S { RWStructuredBuffer<float> out; };\nParameterBlock<S> s;\n` +
  `[SkShader("compute")] [SkWorkgroup(1)] void run() { s.out[0] = ${value}; }\n`;
const constant = (value: number) => `public float shade() { return ${value}.0; }\n`;

describe("sk dev starts the host", () => {
  const host = program(
    "sk-app",
    `import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
if (process.argv.includes("--sk-host-info")) {
  console.log(JSON.stringify({ mode: "dev", skathi: "0", crate: "test", variant: "dev", devtools: true, features: [],
    jscPin: "test", payloadFormat: 1, profile: "debug", devReload: ["effects"] }));
  process.exit(0);
}
const dist = process.env.SK_DIST!;
const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8"));
const effects = process.env.SK_EFFECTS_DIR;
const modules = manifest.modules.map((id: string) => {
  const file = join(dist, "modules", id.split("/").join("__") + ".js");
  return existsSync(file) ? readFileSync(file, "utf8") : "missing " + id;
}).join("\\n");
console.log("HOST " + JSON.stringify({
  version: /VERSION_(\\w+)/.exec(modules)?.[1], missing: /missing \\S+/.exec(modules)?.[0],
  effects: effects ? JSON.parse(readFileSync(join(effects, "effects.json"), "utf8")).effects.map((e: { name: string }) => e.name) : null,
}) + " END");
const owner = Number(process.env.SK_OWNER_PID);
setInterval(() => { try { process.kill(owner, 0); } catch { process.exit(0); } }, 100);
`,
  );
  const dev = (f: ReturnType<typeof app>, env?: Record<string, string>) =>
    new Run(["cli/sk.ts", "dev", f.root, "--exe", host], env);
  const started = async (run: Run) =>
    JSON.parse((await run.next(/HOST .*? END/)).slice("HOST ".length, -" END".length)) as {
      version?: string;
      missing?: string;
      effects: string[] | null;
    };
  const files = (version: string) => ({
    "sk.config.json": '{"name":"dev-loop"}',
    "src/main.ts": `console.log("VERSION_${version}");\n`,
  });

  test("after a build that failed is fixed, never on the previous run's output, and rebuilds a deleted cache", async () => {
    const f = app(files("first"));
    const first = dev(f);
    expect((await started(first)).version).toBe("first");
    await first.stop();

    f.put("src/main.ts", "console.log(;\n");
    const second = dev(f);
    await second.next(/start-up build failed/);
    f.put("src/main.ts", files("second")["src/main.ts"]);
    expect((await started(second)).version).toBe("second");
    expect(second.output.match(/HOST /g)).toHaveLength(1);
    await second.stop();

    rmSync(join(f.dist, "modules"), { recursive: true });
    const third = dev(f);
    expect(await started(third)).toMatchObject({ version: "second" });
    expect(third.output).not.toContain("missing ");
    await third.stop();
  }, 60_000);

  test("after a build that failed as it was published is fixed", async () => {
    const f = app({ ...files("app"), "src/x/y.ts": "1;\n", "src/x__y.ts": "2;\n" });
    const run = dev(f);
    await run.next(/start-up build failed/);
    unlinkSync(join(f.root, "src/x__y.ts"));
    expect(await started(run)).toMatchObject({ version: "app" });
    await run.stop();
  }, 60_000);

  const effect = (name: string, body = "return 1;") =>
    `import sk;\n[SkEffect("${name}")]\nstruct Fx : IEffect {\n    float4 shade(EffectInput input) { ${body} }\n};\n`;

  test.skipIf(!compiler)(
    "once its effects compile, not on the previous run's",
    async () => {
      const f = app({ ...files("app"), "shaders/fx.slang": effect("old") });
      const first = dev(f);
      expect((await started(first)).effects).toEqual(["old"]);
      await first.stop();

      f.put("shaders/fx.slang", effect("fresh", "return broken;"));
      const second = dev(f);
      await second.next(/starts once its effects compile/);
      f.put("shaders/fx.slang", effect("fresh"));
      expect((await started(second)).effects).toEqual(["fresh"]);
      expect(second.output.match(/HOST /g)).toHaveLength(1);
      await second.stop();
    },
    60_000,
  );

  test.skipIf(!compiler)(
    "and hands it the effects again when a file they import changes, or their folder is replaced",
    async () => {
      const f = app({
        ...files("app"),
        "shaders/fx.slang": effect("fx", "return shade();").replace(
          "import sk;",
          'import sk;\nimport "../shared/tint.slang";',
        ),
        "shared/tint.slang": "public float4 shade() { return 1; }\n",
      });
      const run = dev(f);
      expect((await started(run)).effects).toEqual(["fx"]);
      const wgsl = () => readFileSync(join(f.dist, "effects", "fx.wgsl"), "utf8");
      // One save can be more than one file event, and so more than one rebuild.
      const rebuilt = async (value: string) => {
        do await run.next(/effects rebuilt \(fx\) — reloaded/);
        while (!wgsl().includes(value));
      };
      f.put("shared/tint.slang", "public float4 shade() { return 0.25; }\n");
      await rebuilt("0.25");

      renameSync(join(f.root, "shaders"), join(f.root, "away"));
      await run.next(/effects rebuilt \(\)/);
      renameSync(join(f.root, "away"), join(f.root, "shaders"));
      await run.next(/effects rebuilt \(fx\)/);
      f.put("shared/tint.slang", "public float4 shade() { return 0.75; }\n");
      await rebuilt("0.75");
      await run.stop();
    },
    60_000,
  );

  test.skipIf(!compiler)(
    "and compiles the effects again when a folder they import from is renamed",
    async () => {
      const f = app({
        ...files("app"),
        "shaders/fx.slang": effect("fx", "return shade();").replace(
          "import sk;",
          'import sk;\nimport "lib/part.slang";',
        ),
        "shaders/lib/part.slang": "public float4 shade() { return 1; }\n",
      });
      const run = dev(f);
      expect((await started(run)).effects).toEqual(["fx"]);
      renameSync(join(f.root, "shaders/lib"), join(f.root, "shaders/away"));
      await run.next(/lib\/part\.slang/);
      renameSync(join(f.root, "shaders/away"), join(f.root, "shaders/lib"));
      await run.next(/effects rebuilt \(fx\)/);
      await run.stop();
    },
    60_000,
  );

  test("without its effects when there is no compiler for them, not with the previous run's", async () => {
    const f = app({ ...files("app"), "shaders/fx.slang": effect("fresh") });
    mkdirSync(join(f.dist, "effects"), { recursive: true });
    writeFileSync(join(f.dist, "effects", "effects.json"), '{"effects":[{"name":"old"}]}');
    const run = dev(f, { SK_REDSLANGC: join(f.root, "no-compiler") });
    expect((await started(run)).effects).toBeNull();
    await run.stop();
  }, 60_000);
});

describe("build.ts --watch", () => {
  test("rebuilds compiled modules deleted while it runs", async () => {
    const f = app({
      "src/main.ts": 'import { a } from "./a";\nconsole.log(a);\n',
      "src/a.ts": "export const a = 1;\n",
    });
    const run = await watching(f);
    const modules = readdirSync(join(f.dist, "modules")).sort();
    rmSync(join(f.dist, "modules"), { recursive: true });
    await run.next(/full build \(compiled output was deleted\)/);
    expect(readdirSync(join(f.dist, "modules")).sort()).toEqual(modules);
    await run.stop();
  }, 60_000);

  test("rebuilds a deleted worker script", async () => {
    const f = app({
      "src/main.ts": 'new Worker(new URL("./w.ts", import.meta.url), { type: "module" });\n',
      "src/w.ts": "self.postMessage(1);\n",
    });
    const run = await watching(f);
    const workers = join(f.dist, "workers");
    const [script] = readdirSync(workers, { recursive: true, withFileTypes: true }).filter((e) => e.isFile());
    const path = join(script!.parentPath, script!.name);
    unlinkSync(path);
    await run.next(/full build \(compiled output was deleted\)/);
    expect(existsSync(path)).toBe(true);
    await run.stop();
  }, 60_000);

  test("reports the stylesheets and npm modules a rebuild of a deleted cache changed", async () => {
    const f = app({
      "src/main.ts": 'import "./edited.css";\nimport "./same.css";\n',
      "src/edited.css": "a { color: red; }\n",
      "src/same.css": "b { color: red; }\n",
      "node_modules/dep/package.json": '{"name":"dep","main":"index.js"}',
      "node_modules/dep/index.js": "export const dep = 1;\n",
    });
    const run = await watching(f);
    f.put("src/edited.css", "a { color: blue; }\n");
    f.put(
      "src/main.ts",
      'import "./edited.css";\nimport "./same.css";\nimport { dep } from "dep";\nconsole.log(dep);\n',
    );
    rmSync(join(f.dist, "modules"), { recursive: true });
    await run.next(/full build \(compiled output was deleted\)/);
    const told = f.changes().history.map(({ id, kind }) => `${kind} ${id}`);
    expect(told.sort()).toEqual(
      [`css-only ${f.id("src/edited.css")}`, "reload dep", `reload ${f.id("src/main.ts")}`].sort(),
    );
    await run.stop();
  }, 60_000);

  test("comes to rest when the output is inside the folder it watches", async () => {
    const f = app({ "main.ts": "1;\n" });
    const run = await watching({ ...f, entry: join(f.root, "main.ts") });
    f.put("main.ts", "2;\n");
    await run.next(/rev 2: /);
    // Each pass writes this file.
    const last = () => statSync(join(f.dist, "diagnostics.json")).mtimeMs;
    let seen = last();
    for (let since = Date.now(); Date.now() - since < 1000; await Bun.sleep(20)) {
      if (last() === seen) continue;
      seen = last();
      since = Date.now();
    }
    await run.stop();
  }, 20_000);

  // The host skips the changes of a revision that is not above the last one it applied.
  const revOf = (f: ReturnType<typeof app>, path: string) =>
    f.changes().history.find((change) => change.id === f.id(path))!.rev;

  test("publishes above the revisions of the builder it replaces", async () => {
    const f = app({ "src/main.ts": "1;\n" });
    const first = await watching(f);
    f.put("src/main.ts", "2;\n");
    await first.next(/rev 2: /);
    const applied = f.changes().rev;
    await first.stop();

    const second = await watching(f);
    f.put("src/main.ts", "3;\n");
    await second.next(/rev 2: /);
    expect(revOf(f, "src/main.ts")).toBeGreaterThan(applied);
    await second.stop();
  }, 60_000);

  test("publishes above the revisions of another builder of the same folder", async () => {
    const f = app({ "src/main.ts": "0;\n" });
    const first = await watching(f);
    for (const n of [1, 2, 3]) {
      f.put("src/main.ts", `${n};\n`);
      await first.next(/rev \d+: .*main\.ts/);
    }
    let applied = f.changes().rev;
    const second = await watching(f);
    expect(f.changes().rev).toBeGreaterThan(applied);
    for (const n of [4, 5, 6]) {
      applied = f.changes().rev;
      f.put("src/main.ts", `${n};\n`);
      await Promise.all([first, second].map((run) => run.next(/rev \d+: .*main\.ts/)));
      expect(revOf(f, "src/main.ts")).toBeGreaterThan(applied);
    }
    await Promise.all([first.stop(), second.stop()]);
  }, 60_000);

  test("keeps the changes of every revision, for a host that did not see each one", async () => {
    const f = app({ "src/main.ts": 'import "./a";\nimport "./b";\n', "src/a.ts": "1;\n", "src/b.ts": "1;\n" });
    const run = await watching(f);
    f.put("src/a.ts", "2;\n");
    await run.next(/rev 2.*a\.ts/);
    f.put("src/b.ts", "2;\n");
    await run.next(/rev 3.*b\.ts/);
    const { history, rev } = f.changes();
    expect(history).toEqual([
      { id: f.id("src/a.ts"), kind: "reload", rev: expect.any(Number) },
      { id: f.id("src/b.ts"), kind: "reload", rev },
    ]);
    expect(history[0]!.rev).toBeLessThan(rev);
    await run.stop();
  }, 60_000);
});

test("builders started together on one folder all succeed", async () => {
  const names = Array.from({ length: 40 }, (_, n) => `m${n}`);
  const f = app({
    "src/main.ts": names.map((name) => `import "./${name}";\n`).join(""),
    ...Object.fromEntries(names.map((name) => [`src/${name}.ts`, "1;\n"])),
  });
  mkdirSync(f.dist, { recursive: true });
  const builders = Array.from({ length: 4 }, () => new Run(["build.ts", f.entry, f.dist]));
  for (const run of builders) expect([await run.proc.exited, run.output]).toEqual([0, expect.any(String)]);
}, 60_000);

// Windows deletes a watched folder only once its watch is closed.
test.skipIf(process.platform === "win32")(
  "a folder deleted and created again at once is still watched",
  async () => {
    const dir = join(tools, "again");
    mkdirSync(dir);
    let heard = false;
    const watch = watchFolder(dir, (name) => {
      if (name === "new.slang") heard = true;
    });
    rmSync(dir, { recursive: true });
    mkdirSync(dir);
    for (let n = 0; !heard; n++) {
      writeFileSync(join(dir, "new.slang"), String(n));
      await Bun.sleep(20);
    }
    watch.close();
  },
  10_000,
);

describe.skipIf(!compiler)("an edit to a module shaders import", () => {
  const wgsl = (f: ReturnType<typeof app>, key: string) => readFileSync(join(f.dist, "shaders", `${key}.wgsl`), "utf8");

  test("rebuilds and reloads every shader that imports it, in Vue, Svelte, plain modules and workers", async () => {
    const f = app({
      "src/main.ts": 'import fx from "./fx/plain.slang";\nimport "./start";\nimport "./other";\nconsole.log(fx);\n',
      "src/other.ts": "export const untouched = 1;\n",
      "src/View.vue":
        '<script setup lang="ts">\nimport fx from "./fx/view.slang";\nconsole.log(fx);\n</script>\n<template><p>v</p></template>\n',
      "src/Panel.svelte":
        '<script lang="ts">\nimport fx from "./fx/panel.slang";\nconsole.log(fx);\n</script>\n<p>p</p>\n',
      "src/start.ts":
        'export const start = () => new Worker(new URL("./w.ts", import.meta.url), { type: "module" });\n',
      "src/w.ts": 'import fx from "./fx/worker.slang";\nself.postMessage(fx);\n',
      "src/fx/mid.slang": '#include "../../shared/value.slangh"\npublic float shade() { return VALUE; }\n',
      "shared/value.slangh": "#define VALUE 1.0\n",
      ...Object.fromEntries(
        ["plain", "view", "panel", "worker"].map((name) => [`src/fx/${name}.slang`, kernel("import mid;", "shade()")]),
      ),
    });
    const run = await watching(f);
    const edited = async (value: number, edit: () => void) => {
      edit();
      const line = await run.next(/rev \d+: .*/);
      for (const path of ["src/main.ts", "src/View.vue", "src/Panel.svelte"])
        expect(line).toContain(`reload ${f.id(path)}`);
      expect(line).toContain(`restart ${f.id("src/start.ts")}`);
      expect(line).not.toContain("other.ts");
      for (const name of ["plain", "view", "panel", "worker"])
        expect(wgsl(f, `src/fx/${name}`)).toContain(`${value}.0f`);
    };
    const value = join(f.root, "shared", "value.slangh");
    await edited(2, () => f.put("shared/value.slangh", "#define VALUE 2.0\n"));
    await edited(3, () => {
      writeFileSync(`${value}~`, "#define VALUE 3.0\n");
      renameSync(`${value}~`, value);
    });

    unlinkSync(value);
    await run.next(/value\.slangh/);
    await edited(4, () => {
      writeFileSync(join(f.root, "shared", "moved.slangh"), "#define VALUE 4.0\n");
      renameSync(join(f.root, "shared", "moved.slangh"), value);
    });

    rmSync(join(f.root, "shared"), { recursive: true });
    await run.next(/value\.slangh/);
    await edited(5, () => f.put("shared/value.slangh", "#define VALUE 5.0\n"));
    await run.stop();
  }, 120_000);

  test("is built again when its compiled files are deleted", async () => {
    const f = app({
      "src/main.ts": 'import a from "./fx/a.slang";\nimport b from "./b.slang";\nconsole.log(a, b);\n',
      "src/fx/a.slang": kernel("", "1.0"),
      "src/b.slang": kernel("", "2.0"),
    });
    const run = await watching(f);
    rmSync(join(f.dist, "shaders", "src", "fx"), { recursive: true });
    await run.next(/full build \(compiled output was deleted\)/);
    expect(wgsl(f, "src/fx/a")).toContain("1.0f");
    unlinkSync(join(f.dist, "shaders", "src", "b.wgsl"));
    await run.next(/full build \(compiled output was deleted\)/);
    expect(wgsl(f, "src/b")).toContain("2.0f");
    await run.stop();
  }, 60_000);

  test("reaches a module the shader names through a macro, and one created where Slang looks first", async () => {
    const f = app({
      "src/main.ts": 'import a from "./macro.slang";\nimport b from "./lib/nested.slang";\nconsole.log(a, b);\n',
      "src/macro.slang": kernel("#define PART hidden\nimport PART;", "shade()"),
      "src/hidden.slang": constant(1),
      "src/lib/nested.slang": kernel("import lib_part;", "shade()"),
      "src/lib/lib-part.slang": constant(1),
    });
    const run = await watching(f);
    f.put("src/hidden.slang", constant(2));
    await run.next(/rev 2: /);
    expect(wgsl(f, "src/macro")).toContain("2.0f");
    f.put("src/lib/lib_part.slang", constant(3));
    await run.next(/rev 3: /);
    expect(wgsl(f, "src/lib/nested")).toContain("3.0f");
    await run.stop();
  }, 60_000);

  test("is seen when it comes during a build, the start-up build too", async () => {
    // The real compiler, held back once it has read the shader for as long as the file `hold` is there.
    const held = program(
      "redslangc",
      `import { appendFileSync, existsSync } from "node:fs";
const args = process.argv.slice(2);
const child = Bun.spawn([process.env.TEST_COMPILER!, ...args], { stdin: "inherit", stdout: "pipe", stderr: "inherit", windowsHide: true });
const hold = process.env.TEST_HOLD!;
for await (const chunk of child.stdout) {
  if (args[0] === "--serve") {
    appendFileSync(hold + ".log", "compiled\\n");
    while (existsSync(hold)) await Bun.sleep(10);
  }
  process.stdout.write(chunk);
}
process.exit(await child.exited);
`,
    );
    const f = app({
      "src/main.ts": 'import fx from "./fx.slang";\nconsole.log(fx);\n',
      "src/fx.slang": kernel("import part;", "shade()"),
      "src/part.slang": constant(1),
    });
    const hold = join(f.root, "hold");
    const compiles = () => (existsSync(`${hold}.log`) ? readFileSync(`${hold}.log`, "utf8").split("\n").length : 0);
    const compiled = async (after: number) => {
      while (compiles() === after) await Bun.sleep(10);
    };
    mkdirSync(f.dist, { recursive: true });
    writeFileSync(hold, "");
    const run = new Run(["build.ts", f.entry, f.dist, "--watch"], {
      SK_REDSLANGC: held,
      TEST_COMPILER: compiler!,
      TEST_HOLD: hold,
    });
    await compiled(0);
    f.put("src/part.slang", constant(2));
    unlinkSync(hold);
    await run.next(/watching /);
    expect(wgsl(f, "src/fx")).toContain("2.0f");

    const before = compiles();
    writeFileSync(hold, "");
    f.put("src/part.slang", constant(3));
    await compiled(before);
    f.put("src/part.slang", constant(4));
    unlinkSync(hold);
    await run.next(/rev \d+: /);
    await run.next(/rev \d+: /);
    expect(wgsl(f, "src/fx")).toContain("4.0f");
    f.put("src/part.slang", constant(5));
    await run.next(/rev \d+: /);
    expect(wgsl(f, "src/fx")).toContain("5.0f");
    await run.stop();
  }, 60_000);
});
