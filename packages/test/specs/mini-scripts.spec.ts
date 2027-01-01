import { expect, test } from "bun:test";
import { cpSync, existsSync, linkSync, mkdirSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { create } from "../../cli/cli/create";
import { appendedPayloadOf, elfMachine } from "../../cli/cli/elf";
import { readMachOImage } from "../../cli/cli/image-macho";
import { APP_SECTIONS, readImageSections, scriptSections } from "../../cli/cli/image-sections";
import { loadPayload } from "../../cli/cli/payload-info";
import { patchFile, readPe } from "../../cli/cli/pe";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { build, miniHost, miniPlatform, miniWorkDir, removeMiniWorkDir } from "./_mini-app";

test.skipIf(!miniHost)(
  "mini omits script sources even when publicDir and assets give them other keys",
  async () => {
    const work = miniWorkDir();
    try {
      const target = join(work, "source");
      for (const dir of ["src", "public", "assets"]) mkdirSync(join(target, dir), { recursive: true });
      writeFileSync(
        join(target, "sk.config.json"),
        JSON.stringify({ name: "scripts", version: "1.0.0", publicDir: "public", assets: ["public", "assets"] }),
      );
      writeFileSync(
        join(target, "src/main.ts"),
        `new Worker(new URL("../public/worker.js", import.meta.url));
         new AudioContext().audioWorklet.addModule(new URL("../public/tone.js", import.meta.url));`,
      );
      writeFileSync(join(target, "public/worker.js"), "self.postMessage(42);");
      linkSync(join(target, "public/worker.js"), join(target, "assets/alias.js"));
      writeFileSync(
        join(target, "public/tone.js"),
        'registerProcessor("tone", class extends AudioWorkletProcessor {});',
      );
      writeFileSync(join(target, "assets/worker.js"), "unrelated");
      const { out } = await build(work, "scripts", target);
      const { payload } = loadPayload(out);
      expect(payload.entries.filter((entry) => entry.kind === KIND.ASSET).map((entry) => entry.name)).toEqual([
        "assets/worker.js",
      ]);
      expect(payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST)).toBeTruthy();
    } finally {
      await removeMiniWorkDir(work);
    }
  },
  120000,
);

function runScripts(work: string, exe: string, ...args: string[]) {
  const result = Bun.spawnSync([exe, ...args], {
    cwd: dirname(exe),
    windowsHide: true,
    timeout: 30000,
    env: { ...process.env, SK_AUDIO_SILENT: "1", SK_DATA_DIR: join(work, "data") },
  });
  expect(result.exitCode, result.stderr.toString()).toBe(42);
}

async function rebuildSingleFile(work: string, target: string) {
  const config = join(target, "sk.config.json");
  const options: unknown = JSON.parse(readFileSync(config, "utf8"));
  if (!options || typeof options !== "object") throw Error("Invalid test app configuration");
  writeFileSync(config, JSON.stringify({ ...options, publishSingleFile: true }));
  const { out } = await build(work, "scripts", target, "release");
  expect(readdirSync(dirname(out)).filter((name) => name !== ".sk")).toEqual([basename(out)]);
  const { payload } = loadPayload(out);
  expect(payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST)).toBeTruthy();
  expect(payload.entries.some((e) => e.kind === KIND.SCRIPT || e.name.startsWith("_vn/fs/"))).toBe(false);

  const clean = join(work, "standalone");
  mkdirSync(clean);
  const exe = join(clean, basename(out));
  cpSync(out, exe);
  runScripts(work, exe, "--expect-single-file");
  expect(readdirSync(clean)).toEqual([basename(exe)]);

  // Windows can keep the copy we just ran locked after the process exits.
  const offset =
    miniPlatform === "linux"
      ? appendedPayloadOf(out)!.offset + payload.find(KIND.NATIVE_IMAGE, "sk/scripts/0000.image")!.start
      : readPe(out).sections.find((s) => s.name === scriptSections("0000").header)!.raw;
  expect(offset % 4096).toBe(0);
  patchFile(out, offset, Uint8Array.of(0));
  const damaged = Bun.spawnSync([out, "--expect-single-file"], {
    cwd: dirname(out),
    windowsHide: true,
    timeout: 10000,
  });
  expect(damaged.exitCode).not.toBe(42);
  expect(damaged.stderr.toString()).toContain("differs from the native script manifest");
}

test.skipIf(!miniHost)(
  "mini loads Worker and AudioWorklet images from libraries and supports rebuilding as a single file",
  async () => {
    const work = miniWorkDir();
    try {
      const target = join(work, "source", "scripts");
      create(target, { name: "scripts", template: "minimal", platforms: [miniPlatform], agents: "none" });
      cpSync(join(import.meta.dir, "../fixtures/mini/scripts/src"), join(target, "src"), { recursive: true });
      const { out, manifest, host } = await build(work, "scripts", target, "release");
      const { payload } = loadPayload(out);
      const scripts = payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST);
      if (!scripts) throw new Error("Missing native script manifest");
      const mac = miniPlatform === "macos";
      const linux = miniPlatform === "linux";
      const dir = mac ? join(dirname(out), "../Frameworks") : dirname(out);
      for (const key of ["sum.worker", "tone.worklet", "echo.worklet"]) {
        const name = `${key}.image.${mac ? "dylib" : linux ? "so" : "dll"}`;
        expect(existsSync(join(dir, name))).toBe(true);
        const bytes = readFileSync(join(dir, name));
        if (linux) {
          expect(elfMachine(bytes)).toBe("x86_64");
          expect(bytes.readUInt16LE(16)).toBe(3); // ET_DYN
        } else expect(mac ? readMachOImage(bytes) : readImageSections(bytes, APP_SECTIONS)).toBeTruthy();
      }
      if (linux)
        expect(payload.entries.some((e) => e.kind === KIND.NATIVE_IMAGE && e.name.startsWith("sk/scripts/"))).toBe(
          false,
        );
      expect(payload.entries.some((e) => e.kind === KIND.SCRIPT || e.name.startsWith("_vn/fs/"))).toBe(false);
      runScripts(work, out);
      if (linux) {
        const worker = join(dir, "sum.worker.image.so");
        const hidden = `${worker}.bak`;
        renameSync(worker, hidden);
        try {
          const missing = Bun.spawnSync([out], { cwd: work, timeout: 10000 });
          expect(missing.exitCode).not.toBe(42);
          expect(missing.stderr.toString()).toContain("sum.worker.image.so");
          cpSync(join(dir, "tone.worklet.image.so"), worker);
          const swapped = Bun.spawnSync([out], { cwd: work, timeout: 10000 });
          expect(swapped.exitCode).not.toBe(42);
          expect(swapped.stderr.toString()).toContain("differs from the native script manifest");
        } finally {
          renameSync(hidden, worker);
        }
      }
      const path = join(dirname(manifest), "scripts.native.json");
      const text = readFileSync(path, "utf8");
      expect(Buffer.from(payload.bytes(scripts)).toString()).toBe(text);
      const missing = Bun.spawnSync([host, "--sk-check-image", join(dirname(manifest), "app.image"), manifest]);
      expect(missing.exitCode).toBe(1);
      expect(missing.stderr.toString()).toContain("Missing native script manifest");
      writeFileSync(path, text.replace(/"imageSha256": "[a-f0-9]+"/, '"imageSha256": "stale"'));
      const verify = Bun.spawnSync([
        host,
        "--sk-check-image",
        join(dirname(manifest), "app.image"),
        manifest,
        path,
        dir,
      ]);
      expect(verify.exitCode).not.toBe(0);
      expect(verify.stderr.toString()).toContain("differs from the native script manifest");
      if (!mac) await rebuildSingleFile(work, target);
    } finally {
      await removeMiniWorkDir(work);
    }
  },
  240000,
);
