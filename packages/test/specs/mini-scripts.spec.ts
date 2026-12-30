import { expect, test } from "bun:test";
import { cpSync, existsSync, linkSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { create } from "../../cli/cli/create";
import { readMachOImage } from "../../cli/cli/image-macho";
import { APP_SECTIONS, readImageSections } from "../../cli/cli/image-sections";
import { loadPayload } from "../../cli/cli/payload-info";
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

test.skipIf(!miniHost)(
  "mini loads dedicated Worker and AudioWorklet images without script sources",
  async () => {
    const work = miniWorkDir();
    try {
      const target = join(work, "source", "scripts");
      create(target, { name: "scripts", template: "minimal", platforms: [miniPlatform], agents: "none" });
      cpSync(join(import.meta.dir, "../fixtures/mini/scripts/src"), join(target, "src"), { recursive: true });
      const { out, manifest, host } = await build(work, "scripts", target);
      const { payload } = loadPayload(out);
      const scripts = payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST);
      if (!scripts) throw new Error("Missing native script manifest");
      const mac = miniPlatform === "macos";
      const dir = mac ? join(dirname(out), "../Frameworks") : dirname(out);
      for (const key of ["sum.worker", "tone.worklet", "echo.worklet"]) {
        const name = `${key}.image.${mac ? "dylib" : "dll"}`;
        expect(existsSync(join(dir, name))).toBe(true);
        const bytes = readFileSync(join(dir, name));
        expect(mac ? readMachOImage(bytes) : readImageSections(bytes, APP_SECTIONS)).toBeTruthy();
      }
      expect(payload.entries.some((e) => e.kind === KIND.SCRIPT || e.name.startsWith("_vn/fs/"))).toBe(false);
      const result = Bun.spawnSync([out], {
        cwd: dirname(out),
        windowsHide: true,
        timeout: 30000,
        env: { ...process.env, SK_AUDIO_SILENT: "1", SK_DATA_DIR: join(work, "data") },
      });
      expect(result.exitCode, result.stderr.toString()).toBe(42);
      const path = join(dirname(manifest), "scripts.native.json");
      const text = readFileSync(path, "utf8");
      expect(Buffer.from(payload.bytes(scripts)).toString()).toBe(text);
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
    } finally {
      await removeMiniWorkDir(work);
    }
  },
  150000,
);
