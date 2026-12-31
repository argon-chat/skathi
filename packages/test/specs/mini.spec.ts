// Opt in with SK_MINI_HOST set to an existing Win64 mini host. These tests never build a host.
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { APP_SECTIONS, readImageSections } from "../../cli/cli/image-sections";
import { loadPayload } from "../../cli/cli/payload-info";
import { readFileRange, readPe } from "../../cli/cli/pe";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { miniHost, miniPlatform, removeMiniWorkDir } from "./_mini-app";
import { build, check, inspect, miniWorkDir, sequencer, type Snapshot, type WindowFrame } from "./_mini";

const T = 150_000;
const verifyGC = { SK_GC_VERIFY: "1" };
const guardGC = { ...verifyGC, SK_GC_EVERY_GUARD: "1" };

function textSection(file: string) {
  const section = readPe(file).sections.find((s) => s.name === ".text");
  if (!section) throw Error("No machine code section in " + file);
  return Buffer.from(readFileRange(file, section.raw, section.rawSize));
}

function verifyImage(exe: string, manifest: string, host: Buffer) {
  expect(textSection(exe).equals(host)).toBe(true);
  const image = readImageSections(readFileSync(exe), APP_SECTIONS);
  if (!image) throw Error("No AOT image sections in " + exe);
  expect(readFileSync(join(dirname(manifest), "app.image")).equals(image)).toBe(true);
  const { payload } = loadPayload(exe);
  const packed = payload.find(KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST);
  if (!packed) throw Error("No native manifest in " + exe);
  expect(readFileSync(manifest).equals(payload.bytes(packed))).toBe(true);
  expect(
    payload.entries.some((e) => e.kind === KIND.SCRIPT || e.kind === KIND.BYTECODE || e.kind === KIND.NATIVE_IMAGE),
  ).toBe(false);
}

function plateau(frames: Snapshot[]) {
  for (const key of ["live", "hostObjects", "buffers"] as const) {
    const values = frames.slice(4).map((f) => f[key]);
    const mid = Math.floor(values.length / 2);
    const early = values.slice(0, mid);
    const late = values.slice(mid);
    expect(Math.max(...late), key).toBeLessThanOrEqual(Math.max(...early));
    expect(Math.min(...late), key).toBeLessThanOrEqual(Math.min(...early));
  }
}

function hits(frame: WindowFrame) {
  return frame.rows
    .filter((r) => r.classes.includes("step"))
    .map((r) => (r.classes.includes("accent") ? 2 : r.classes.includes("on") ? 1 : 0));
}

describe.skipIf(!miniHost || miniPlatform !== "windows")("sk build --aot", () => {
  let work: string;
  beforeAll(() => {
    work = miniWorkDir();
  });
  afterAll(async () => {
    if (work) await removeMiniWorkDir(work);
  });

  test(
    "safepoints reclaim a million arrays in one synchronous call and protect callback frames",
    async () => {
      const { iterations, synchronous, nested, suspended } = await import("../fixtures/mini/gc-loop/src/workload");
      const { out } = await build(work, "gc-loop");
      const loop = await inspect(out, ["Long loop", "gc:full"], verifyGC);
      expect(loop[1]!.labels[1]).toBe("Checksum " + synchronous(iterations));
      expect(loop[1]!.safepointCollections).toBeGreaterThan(loop[0]!.safepointCollections);
      expect(loop[2]!.reclaimed - loop[0]!.reclaimed).toBeGreaterThanOrEqual(iterations * 6);
      expect(loop[2]!.peakSlots).toBeLessThan(65536);
      const calls = await inspect(out, ["Callbacks"], verifyGC);
      expect(calls[1]!.labels[1]).toBe(await nested(4096));
      expect(calls[1]!.safepointCollections - calls[0]!.safepointCollections).toBeGreaterThanOrEqual(24);
      expect(calls[1]!.peakSlots).toBeLessThan(20000);
      const resumed = await suspended();
      for (const env of [verifyGC, guardGC]) {
        const frames = await inspect(out, ["Suspend", "gc:full", "wait:100", "gc:full"], env);
        expect(frames[2]!.labels[1]).toBe("Waiting");
        expect(frames[2]!.timers).toBe(1);
        expect(frames[2]!.buffers - frames[0]!.buffers).toBe(64);
        expect(frames[3]!.labels[1]).toBe(resumed);
        expect(frames[4]!.labels[1]).toBe(resumed);
        expect(frames[4]!.timers).toBe(0);
        expect(frames[4]!.buffers).toBe(frames[0]!.buffers);
        if (env === guardGC) expect(frames[3]!.safepointCollections).toBeGreaterThan(frames[0]!.safepointCollections);
      }
    },
    T,
  );

  test(
    "native pins and timer closures survive await and release cyclic graphs",
    async () => {
      const { out } = await build(work, "gc");
      const full = "gc:full";
      const cycle = ["Hold", full, full, "Churn", full, "wait:100", "Release", full, full, "Churn", full];
      const frames = await inspect(
        out,
        [
          ...Array.from({ length: 20 }, () => cycle).flat(),
          ...Array.from({ length: 100 }, () => ["wait:1", full]).flat(),
        ],
        verifyGC,
      );
      const held: Snapshot[] = [],
        released: Snapshot[] = [],
        recycled: Snapshot[] = [];
      for (let i = 0; i < 20; i++) {
        const at = (index: number) => frames[i * cycle.length + index]!;
        for (const j of [2, 3, 5]) expect(at(j).labels[1]).toBe("Waiting " + (i + 1));
        expect(at(6).labels[1]).toBe("Alive " + (i + 1));
        expect(at(9).labels[1]).toBe("Released " + (i + 1));
        expect(at(6).callbacks).toBeGreaterThan(at(5).callbacks);
        for (const k of ["live", "hostObjects", "buffers"] as const) expect(at(5)[k]).toBeGreaterThan(at(9)[k]);
        held.push(at(5));
        released.push(at(9));
        recycled.push(at(11));
      }
      for (const samples of [held, released, recycled, frames.slice(-200).filter((_, i) => i % 2 === 1)])
        plateau(samples);
    },
    T,
  );

  test(
    "barriers retain young references in old owners and WeakRef keeps a target for one job",
    async () => {
      const { out } = await build(work, "gc-barriers");
      const cycle = ["gc:full", "Store", "gc:minor", "gc:minor", "Verify", "Reset owners", "gc:full", "Audit"];
      const frames = await inspect(out, Array.from({ length: 8 }, () => cycle).flat(), verifyGC);
      for (let i = 0; i < 8; i++) {
        const at = (index: number) => frames[i * cycle.length + index]!;
        expect(at(1).fullCollections).toBeGreaterThan(at(0).fullCollections);
        expect(at(2).labels[1]).toBe("Stored 11");
        expect(at(2).minorCollections).toBe(at(1).minorCollections);
        for (const j of [3, 4]) {
          expect(at(j).minorCollections).toBeGreaterThan(at(j - 1).minorCollections);
          expect(at(j).fullCollections).toBe(at(1).fullCollections);
          expect(at(j).buffers).toBe(256);
        }
        expect(at(5).labels[1]).toBe("Live 11 / 20928 / 11,12,13,14,15,16,17,118,19,20,21,22");
        expect(at(6).labels[1]).toBe("Reset");
        expect(at(7).buffers).toBe(0);
        expect(at(8).labels[1]).toBe("Remaining 0");
      }
      const forced = await inspect(out, ["Store", "Reset owners", "gc:full", "Audit"], guardGC);
      expect(forced[2]!.safepointCollections - forced[1]!.safepointCollections).toBeGreaterThanOrEqual(128);
      expect(forced[2]!.labels[1]).toBe("Reset");
      expect(forced[4]!.labels[1]).toBe("Remaining 0");
    },
    T,
  );

  test(
    "incremental marking rescans modified objects and bounds large typed arrays without .buffer",
    async () => {
      const { inspectArrays, inspectGraph, keep, mutate, replace, width } =
        await import("../fixtures/mini/gc-incremental/src/graph");
      const { out } = await build(work, "gc-incremental");
      const cycle = [
        "gc:begin",
        "Mutate",
        "gc:slice",
        "Mutate",
        "gc:slice",
        "Mutate",
        "gc:finish",
        "Verify",
        "gc:full",
        "Verify",
      ];
      const frames = await inspect(out, ["gc:full", ...Array.from({ length: 6 }, () => cycle).flat()], {
        ...verifyGC,
        SK_GC_SLICE_STRESS: "1",
      });
      for (let i = 0; i < 6; i++) {
        const at = (index: number) => frames[1 + i * cycle.length + index]!;
        expect(at(0).marking).toBe(false);
        for (let j = 1; j <= 6; j++) {
          expect(at(j).marking).toBe(true);
          const delta = at(j).markSlices - at(j - 1).markSlices;
          expect(delta).toBeGreaterThanOrEqual(j % 2 === 0 ? 8 : 1);
          if (j % 2 === 0) expect(at(j).labels[1]).toBe(mutate());
        }
        expect(at(7).marking).toBe(false);
        expect(at(7).incrementalCollections).toBeGreaterThan(at(0).incrementalCollections);
        const expected = inspectGraph();
        expect(at(8).labels[1]).toBe(expected);
        expect(at(9).fullCollections).toBeGreaterThan(at(8).fullCollections);
        expect(at(10).labels[1]).toBe(expected);
      }
      expect(frames.at(-1)!.rescanWrites).toBeGreaterThan(frames[1]!.rescanWrites);

      const rotations = 18;
      const batch = [...Array.from({ length: rotations }, () => "Rotate"), "gc:full", "Count"];
      const arrays = await inspect(out, ["gc:full", ...batch, ...batch, "Drop", "gc:full", "Count"], verifyGC);
      const baseline = arrays[1]!.typedBytes;
      const bytes = width * 8;
      expect(arrays.every((frame) => frame.buffers === 0)).toBe(true);
      for (const from of [2, 2 + batch.length]) {
        for (const frame of arrays.slice(from, from + rotations)) {
          replace();
          expect(frame.labels[1]).toBe(inspectArrays());
        }
        expect(arrays[from + rotations]!.typedBytes - baseline).toBe(bytes * keep);
        expect(arrays[from + rotations + 1]!.labels[1]).toBe(inspectArrays() + " / live " + keep);
      }
      expect(Math.max(...arrays.map((frame) => frame.typedBytes - baseline))).toBeLessThan(bytes * rotations);
      expect(arrays.at(-2)!.typedBytes).toBe(baseline);
      expect(arrays.at(-1)!.labels[1]).toBe("Arrays 0 / 0 / live 0");
    },
    T,
  );

  test(
    "frozen owners are collectible, nested objects stay mutable and strings do not grow the static pool",
    async () => {
      const { drop, freeze, update, verify } = await import("../fixtures/mini/gc-immutable/src/model");
      const { out } = await build(work, "gc-immutable");
      const actions: string[] = [],
        labels: string[] = ["Ready"];
      function step(name: string, value = labels.at(-1)!) {
        actions.push(name);
        labels.push(value);
      }
      for (let i = 0; i < 4; i++) {
        step("Freeze", freeze());
        step("gc:full");
        for (let j = 0; j < 5; j++) {
          step("Update", update());
          step("gc:minor");
          step("Verify", verify());
          step("gc:full");
          step("Verify", verify());
        }
        step("Drop", drop());
        step("gc:full");
        step("Audit", "Remaining 0 of 6");
      }
      for (const env of [verifyGC, guardGC]) {
        const frames = await inspect(out, actions, env);
        expect(frames.map((f) => f.labels[1])).toEqual(labels);
        const start = frames[0]!;
        expect(start.staticStrings).toBeGreaterThan(0);
        expect(start.staticBytes).toBeGreaterThan(0);
        for (const [i, frame] of frames.entries()) {
          expect(frame.staticStrings).toBe(start.staticStrings);
          expect(frame.staticBytes).toBe(start.staticBytes);
          if (actions[i - 1] === "gc:minor") {
            expect(frame.minorCollections).toBeGreaterThan(frames[i - 1]!.minorCollections);
            if (env === verifyGC) expect(frame.fullCollections).toBe(frames[i - 2]!.fullCollections);
          }
          if (actions[i - 1] === "Audit") expect(frame.buffers).toBe(0);
        }
        if (env === guardGC) expect(frames.at(-1)!.safepointCollections).toBeGreaterThan(frames.length);
      }
    },
    T,
  );

  test(
    "Vue lists persist, Svelte receives props, timers and promise jobs preserve order",
    async () => {
      const pack = await build(work, "packlist");
      const storage = { SK_TEST_STORE: work };
      const p = await check(pack.out, ["Pack", "+ Tripod", "Remove", "Unpack all"], storage);
      for (const [i, label] of ["3 / 4 packed", "3 / 5 packed", "2 / 4 packed", "0 / 4 packed"].entries())
        expect(p[i + 1]!.labels).toContain(label);
      expect((await inspect(pack.out, [], storage))[0]!.labels).toContain("0 / 4 packed");
      const b = await check((await build(work, "brew")).out, ["+", "1:18", "Reset"]);
      for (const [i, label] of ["288 g", "304 g", "342 g", "288 g"].entries()) expect(b[i]!.labels).toContain(label);
      const pulse = await check((await build(work, "pulse")).out, [
        "+4",
        "text:1",
        "Clear",
        "Restore",
        "Start",
        "wait:300",
        "Stop",
      ]);
      expect(pulse[1]!.labels).toContain("116");
      expect(pulse[3]!.labels).toContain("0 active · 0 accents");
      expect(pulse[6]!.labels).toContain("Beat 2 / 8");
      expect(pulse[7]!.labels).toContain("Stopped");
      const q = await check((await build(work, "queue")).out, ["Run", "wait:80"]);
      expect(q[1]!.labels.slice(2)).toEqual(["start", "sync", "queued", "then 7"]);
      expect(q[2]!.labels.slice(6)).toEqual(["await 42", "caught reason", "all 2,3", "catch error", "finally"]);
    },
    T,
  );

  test(
    "the sequencer template plays the same audio across collections and edited TypeScript changes only the app",
    async () => {
      const source = sequencer(work);
      const initial = await build(work, "sk16", source);
      const hostCode = textSection(initial.host);
      verifyImage(initial.out, initial.manifest, hostCode);
      const storage = { SK_TEST_STORE: work };
      const sk = await check(
        initial.out,
        [
          "wait:650",
          "wheelup:Tempo",
          "Kick step 1",
          "right:Kick step 1",
          "Copy →",
          "‹",
          "›",
          "Clear",
          "A",
          "Copy pattern",
          "wait:1300",
          "key:Space",
          "wait:310",
          "key:Space",
          "drop:tempo = 172",
          "drop:[bad",
        ],
        storage,
      );
      expect(sk[1]!.effects).toBeGreaterThanOrEqual(120);
      expect(sk[2]!.labels).toContain("120 BPM");
      expect(hits(sk[1]!)).toHaveLength(96);
      expect(hits(sk[3]!)[0]).toBe(0);
      expect(hits(sk[4]!)[0]).toBe(2);
      expect(hits(sk[5]!)).toEqual(hits(sk[4]!));
      expect(hits(sk[6]!)).not.toEqual(hits(sk[5]!));
      expect(hits(sk[7]!)).toEqual(hits(sk[5]!));
      expect(hits(sk[8]!).every((n) => n === 0)).toBe(true);
      expect(hits(sk[9]!)).toEqual(hits(sk[4]!));
      expect(sk[10]!.labels).toContain("Copied");
      expect(sk[11]!.labels).toContain("Copy pattern");
      expect(sk[12]!.labels).toContain("Stop");
      expect(sk[13]!.labels[4]).toMatch(/step 0[2-4]/);
      expect(sk[14]!.labels).toContain("Play");
      expect(sk[15]!.labels).toContain("172 BPM");
      expect(sk[16]!.labels.some((label) => label.includes("TOML parse error"))).toBe(true);
      const again = await inspect(initial.out, ["Play", "wait:300", "Stop"], storage);
      expect(again[0]!.labels).toContain("172 BPM");
      expect(again[2]!.peak).toBeGreaterThan(0);
      expect(again[3]!.timers).toBe(0);

      const ticks = ["Play", ...Array.from({ length: 120 }, () => "wait:16"), "Stop", "gc:full"];
      const normal = await inspect(initial.out, ticks);
      const stress = await inspect(initial.out, ticks, { SK_GC_STRESS: "1" });
      expect(normal.some((frame) => frame.peak > 0.1)).toBe(true);
      expect(normal.at(-1)!.audioMajors).toBeGreaterThan(0);
      expect(normal.at(-1)!.minorCollections).toBeGreaterThan(0);
      expect(normal.at(-1)!.incrementalCollections).toBeGreaterThan(0);
      expect(normal.at(-1)!.markSlices).toBeGreaterThan(0);
      expect(stress.at(-1)!.fullCollections).toBeGreaterThan(normal.at(-1)!.fullCollections);
      expect(normal.map((frame) => frame.labels)).toEqual(stress.map((frame) => frame.labels));
      expect(Math.max(...normal.map((f, i) => Math.abs(f.peak - stress[i]!.peak)))).toBeLessThanOrEqual(1e-6);

      const path = join(source, "src/lib/sequencer.svelte.ts");
      const text = readFileSync(path, "utf8");
      expect(text).toContain("this.pattern + 1");
      expect(text).toContain("i - by");
      writeFileSync(path, text.replace("this.pattern + 1", "this.pattern + 2").replace("i - by", "i + by"));
      const changed = await build(work, "reversed", source);
      verifyImage(changed.out, changed.manifest, hostCode);
      const trial = await check(changed.out, ["wait:650", "Copy →", "‹", "key:Space", "wait:320", "key:Space"]);
      const before = hits(trial[2]!);
      expect(before).toEqual(hits(trial[1]!));
      expect(hits(trial[3]!).slice(0, 16)).toEqual([before[15]!, ...before.slice(0, 15)]);
      expect(hits(trial[3]!)).not.toEqual(hits(sk[6]!));
      expect(trial[5]!.labels[4]).toMatch(/^C ·/);
    },
    T,
  );

  test(
    "redjs constructors and Web API results survive repeated GPUI calls",
    async () => {
      const { out } = await build(work, "websuite");
      writeFileSync(join(dirname(out), "beside-exe.txt"), "not a packaged asset");
      const probe = Bun.spawnSync([out, "--web-globals"], { windowsHide: true, timeout: 10_000 });
      expect(probe.exitCode, probe.stderr.toString()).toBe(0);
      const catalog: unknown = JSON.parse(probe.stdout.toString());
      expect(catalog).toMatchObject({
        members: {
          AudioContext: expect.arrayContaining(["createOscillator", "createGain"]),
          GPUDevice: expect.arrayContaining(["createBuffer", "createComputePipeline"]),
          GPUBuffer: expect.arrayContaining(["mapAsync", "getMappedRange"]),
          ReadableStream: expect.arrayContaining(["getReader"]),
          SubtleCrypto: expect.arrayContaining(["digest"]),
        },
        statics: { URL: expect.arrayContaining(["createObjectURL"]) },
      });
      const cases = [
        ["URL", "https://demo.test/a/pack?name=a+b&z=7 last"],
        ["URLSearchParams", "abc 2 tag=x&pin=%26"],
        ["URLPattern", "42 false"],
        ["Headers", "x-count=2 / x-mode=A, B false"],
        ["Header rejection", "TypeError"],
        ["Text codec", "7 208 ZЯ🌍"],
        ["Encode into", "2 3 175 0"],
        ["Base64", "/0E= ÿA"],
        ["Blob", "4 text/plain Ω"],
        ["File", "beat.txt 125 true sk"],
        ["FormData", "red/blue green false"],
        ["URL across timer", "?a=5 true"],
        ["Path2D", "6 11 7 13 9"],
        ["ImageData", "srgb 1 2 192"],
        ["Request", "POST 2 true false line"],
        ["Response", "201 true yes 12 true"],
        ["Data fetch", "200 Skathi"],
        ["Local fetch", "404 404 404"],
        ["Blob fetch", "200 step revoked"],
        ["Events", "hit false true"],
        ["Abort", "abort true stopped stopped"],
        ["DOMException", "AbortError 20 cancelled"],
        ["Geometry", "12 6 5 7"],
        ["Performance", "true"],
        ["Stream", "a/b true false"],
        ["Structured clone", "8 42 true"],
        ["Navigator", "Win32 true true"],
        ["XMLSerializer", "<note>a &amp; b</note>"],
        ["Document", "SPAN purple"],
      ] as const;
      const steps = [...cases, ...cases];
      const frames = await check(
        out,
        steps.flatMap(([label]) => [label, "wait:40"]),
      );
      expect(frames[0]!.labels.slice(3)).toEqual(cases.map(([label]) => label));
      for (const [i, [name, result]] of steps.entries()) {
        expect(frames[2 * i + 2]!.labels.slice(1, 3), name).toEqual([name + " / " + (i + 1), result]);
      }
    },
    T,
  );

  test(
    "WebGPU buffer readback, compute shaders, offline audio, canvas and IndexedDB",
    async () => {
      const gpu = await check((await build(work, "device")).out, ["Run test", "gpu:idle", "Run test", "gpu:idle"]);
      for (const n of [2, 4]) {
        expect(gpu[n]!.labels).toContain("Verified");
        expect(gpu[n]!.labels).toContain("16 / 16 bytes");
      }
      const { out } = await build(work, "advanced");
      const cases = [
        ["Offline audio", "4800 frames / 1000 Hz / true / closed"],
        ["WGSL compute", [2, 5, 11, 37].map((x, i) => x * x + i + 1).join(" ")],
        ["Buffer aliases", [0x3344, 0x78, 0x7856, 0x5678].join(" ")],
        ["Buffer transfer", "0 0 true 19 205"],
        ["Canvas 2D", "10 20 30 255 / 0 0"],
        ["IndexedDB", "mint 81 / 0"],
      ] as const;
      for (const [name, result] of cases) {
        const frames = await inspect(out, [name, "web:idle", name, "web:idle"]);
        for (const i of [1, 2]) expect(frames[i * 2]!.labels.slice(1, 3), name).toEqual([name + " / " + i, result]);
      }
    },
    T,
  );

  test(
    "HTTP and WebSocket on loopback, Web Crypto, FileReader and compression",
    async () => {
      const { out } = await build(work, "transport");
      const server = Bun.serve({
        hostname: "127.0.0.1",
        port: 0,
        async fetch(req, s) {
          if (s.upgrade(req)) return;
          if (req.method === "POST")
            return new Response("echo " + (await req.text()), { status: 201, headers: { "X-Check": "ok" } });
          return new Response("local");
        },
        websocket: {
          message(ws, data) {
            ws.send("reply " + data);
          },
        },
      });

      try {
        writeFileSync(join(work, "transport.json"), JSON.stringify({ port: String(server.port) }));
        const expected = {
          fetch: "201 ok echo probe Ω",
          XMLHttpRequest: "200 local",
          WebSocket: "reply Skathi",
          "Web Crypto": new Bun.CryptoHasher("sha256").update("Skathi").digest("hex"),
          FileReader: "data Ω",
          gzip: "small payload",
        };

        for (const [name, result] of Object.entries(expected)) {
          const frames = await inspect(out, [name, "web:idle", name, "web:idle"], {
            SK_TEST_STORE: work,
            SK_REAL_CLOCK: "1",
          });
          for (const i of [2, 4]) expect(frames[i]!.labels[0], name).toBe(result);
        }
      } finally {
        server.stop(true);
      }
    },
    T,
  );
});
