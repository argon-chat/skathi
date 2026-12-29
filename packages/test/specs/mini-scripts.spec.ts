import { expect, test } from "bun:test";
import { cpSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { create } from "../../cli/cli/create";
import { APP_SECTIONS, readImageSections } from "../../cli/cli/image-sections";
import { loadPayload } from "../../cli/cli/payload-info";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { build, miniHost, miniWorkDir, removeMiniWorkDir } from "./_mini-app";

test.skipIf(!miniHost)(
  "mini loads dedicated Worker and AudioWorklet images without script sources",
  async () => {
    const work = miniWorkDir();
    try {
      const target = join(work, "source", "scripts");
      create(target, { name: "scripts", template: "minimal", platforms: ["windows"], agents: "none" });
      cpSync(join(import.meta.dir, "../fixtures/mini/scripts/src"), join(target, "src"), { recursive: true });
      const { out, manifest, host } = await build(work, "scripts", target);
      const { payload } = loadPayload(out);
      const scripts = payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST);
      if (!scripts) throw new Error("Missing native script manifest");
      const dir = dirname(out);
      const images = ["sum.worker.image.dll", "tone.worklet.image.dll", "echo.worklet.image.dll"];
      for (const name of images) {
        expect(existsSync(join(dir, name))).toBe(true);
        expect(readImageSections(readFileSync(join(dir, name)), APP_SECTIONS)).toBeTruthy();
      }
      expect(payload.entries.some((e) => e.kind === KIND.SCRIPT || e.name.startsWith("_vn/fs/"))).toBe(false);
      const result = Bun.spawnSync([out], {
        cwd: dir,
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
