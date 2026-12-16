// Runs a shader-library golden table end to end: one effect per tile of fixtures/shader-table, each
// encoding its cases' results into pixels, read back from a screenshot and compared case by case.

import { afterAll, expect, test } from "bun:test";
import { readFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { compileAppEffects, writeEffectFiles } from "../../cli/effects/compile";
import { resolveCompiler } from "../../cli/effects/redslangc";
import { type Case, decode, effectHeight, misses, tableEffect } from "../../cli/test/shader-table";
import { launch, readPng, SCREENSHOTS, SkCommandError, type SkApp } from "../src/index";

const W = 300;
const TILES = 8;
const TILE_HEIGHT = 60;
const HOSTS = 3;
const T = 120_000;

export interface Table {
  label: string;
  imports: string[];
  declarations?: string;
  cases: Case[];
}

export async function shaderTable({ label, imports, declarations = "", cases }: Table): Promise<void> {
  const stress = process.platform === "darwin" && label === "shader-noise-2";
  const per = Math.ceil(cases.length / TILES);
  const chunks = Array.from({ length: TILES }, (_, i) => cases.slice(i * per, (i + 1) * per));
  const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
  const scratch = mkdtempSync(join(tmpdir(), `sk-${label}-`));
  const effectsDir = join(scratch, "effects");
  if (compiler && SCREENSHOTS) {
    mkdirSync(join(scratch, "shaders"));
    chunks.forEach((chunk, i) =>
      writeFileSync(
        join(scratch, "shaders", `table${i}.slang`),
        tableEffect(`table${i}`, chunk, imports, declarations).replace(
          "uint2(input.px);",
          stress ? "uint2(input.px) % uint2(64, 3);" : "uint2(input.px);",
        ),
      ),
    );
    writeEffectFiles(effectsDir, (await compileAppEffects(scratch, compiler)).files);
  }
  afterAll(() => rmSync(scratch, { recursive: true, force: true }));

  async function results(app: SkApp, scale: number): Promise<number[][][]> {
    const shot = readPng(await app.screenshot(undefined, "render_to_image"));
    return chunks.map((chunk, i) => {
      const top = Math.round(i * TILE_HEIGHT * scale);
      if (effectHeight(chunk.length) > TILE_HEIGHT * scale) throw new Error(`tile ${i} is too short for its cases`);
      try {
        return decode(chunk.length, (x, y) => shot.at(x, top + y));
      } catch (e) {
        throw new Error(`tile ${i}: ${e instanceof Error ? e.message : String(e)}`);
      }
    });
  }

  async function stableTiles(app: SkApp): Promise<number[][][]> {
    const scale = Number(await app.eval("devicePixelRatio"));
    let last: unknown = null;
    const deadline = Date.now() + 25_000;
    while (Date.now() < deadline) {
      try {
        const first = await results(app, scale);
        const second = await results(app, scale);
        const unstable = first.flatMap((t, i) => (Bun.deepEquals(t, second[i]) ? [] : [i]));
        if (unstable.length) throw new Error(`tiles ${unstable.join(", ")} differ between two screenshots in a row`);
        return first;
      } catch (e) {
        // A failed render does not heal: a virtual Metal device ignores every later submission from
        // a process whose command buffer faulted.
        if (e instanceof SkCommandError) throw e;
        last = e;
        await new Promise((r) => setTimeout(r, 200));
      }
    }
    throw last;
  }

  // Decodes only a frame that two screenshots in a row agree on, from a fresh host after a failed render.
  test.skipIf(!compiler || !SCREENSHOTS)(
    `${imports[imports.length - 1]} matches the float64 reference on the GPU, case by case`,
    async () => {
      let tiles: number[][][] | null = null;
      let fault: unknown = null;
      for (let host = 0; host < (stress ? 1 : HOSTS) && !tiles; host++) {
        const app = await launch({
          app: "packages/test/fixtures/shader-table/src/main.ts",
          window: [W, TILES * TILE_HEIGHT],
          label,
          env: { SK_EFFECTS_DIR: effectsDir, SK_WINDOW_FOCUS: "never", SK_LOG: "gpui_platform_apple=info" },
        });
        try {
          tiles = await stableTiles(app);
        } catch (e) {
          if (stress) {
            console.info("Metal initial read", String(e));
            await app.eval(
              'document.querySelectorAll("#root > div").forEach(el => {el.style.display="none"}); document.getElementById("root").style.background="#00ff00";true',
            );
            const green = readPng(await app.screenshot(undefined, "render_to_image")).at(2, 2);
            console.info("Metal same host after fault", green);
            expect(green).toEqual([0, 255, 0]);
            throw e;
          }
          if (!(e instanceof SkCommandError)) throw e;
          fault = e;
        } finally {
          if (process.platform === "darwin") {
            console.log(
              "Metal",
              label,
              readFileSync(app.hostLog, "utf8")
                .split("\n")
                .filter((l) => l.includes("Metal command") || l.includes("Metal device lost"))
                .join("\n"),
            );
          }
          await app.close();
        }
      }
      if (!tiles) throw fault;
      const failures = chunks.flatMap((chunk, i) =>
        chunk.flatMap((c, j) => {
          const bad = misses(c, tiles![i]![j]!);
          return bad.length ? [`${c.name}: ${bad.join(", ")}`] : [];
        }),
      );
      expect(failures).toEqual([]);
    },
    T,
  );
}
