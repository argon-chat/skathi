// What do many small live surfaces cost the UI thread?
//
//   cargo build -p sk-app --example surface
//   bun scripts/surface-copies.ts [seconds per count]        default: 12
//
// 1, 8 and 32 `<sk-surface>`s, each given a new 256×256 D3D12 frame 60 times a second in the real
// host. Windows only. Nothing here asserts; it is an instrument.

import { join } from "node:path";
import { EXE_SUFFIX, launch, REPO, TARGET } from "../packages/test/src/index";

type Cost = { cpuMs: number; submits: number; shown: number };

const seconds = Number(process.argv[2] ?? 12);
const app = await launch({
  app: "packages/test/fixtures/surfaces/src/main.ts",
  exe: process.env.SURFACE_EXE ?? join(REPO, "target", TARGET, "debug", "examples", `surface${EXE_SUFFIX}`),
  window: [960, 480],
  scale: 1,
  label: "surface-copies",
});

async function call(name: string, ...args: unknown[]): Promise<unknown> {
  await app.eval(
    `globalThis.answer = ""; hostCall(${JSON.stringify(name)}, ...${JSON.stringify(args)}).then(` +
      `(v) => (answer = JSON.stringify({ ok: v })), (e) => (answer = JSON.stringify({ err: String(e) }))); 0`,
  );
  for (;;) {
    const raw = String(await app.eval("answer"));
    if (raw) {
      const { ok, err } = JSON.parse(raw) as { ok?: unknown; err?: string };
      if (err !== undefined) throw new Error(`${name}: ${err}`);
      return ok;
    }
    await Bun.sleep(20);
  }
}

const cost = async () => (await call("uiCost")) as Cost;

try {
  const rows: Record<string, string | number>[] = [];
  for (const count of [1, 8, 32]) {
    await app.eval(`show(${count}); 0`);
    await call("many", count, 60);
    await Bun.sleep(1500);
    const from = await cost();
    await Bun.sleep(seconds * 1000);
    const to = await cost();
    const frames = to.shown - from.shown;
    rows.push({
      surfaces: count,
      "frames/s": (frames / seconds).toFixed(1),
      "UI-thread CPU, ms per frame": ((to.cpuMs - from.cpuMs) / frames).toFixed(3),
      "submits per frame": ((to.submits - from.submits) / frames).toFixed(2),
    });
  }
  console.table(rows);
} finally {
  await app.close();
}
