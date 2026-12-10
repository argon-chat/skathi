import { resolve } from "node:path";
import { EXE_SUFFIX, launch, REPO, TARGET } from "../../packages/test/src/index";

const exe = process.argv[2] ?? resolve(REPO, "target", TARGET, "release", `sk-app${EXE_SUFFIX}`);
type Frame = {
  build?: { ms: number };
  restyle?: { ms: number; nodes: number };
  draw?: { layoutReq: number; taffy: number; prepaint: number; paint: number };
};

function distribution(values: number[]) {
  values.sort((a, b) => a - b);
  const at = (p: number) => values[Math.ceil(values.length * p) - 1];
  return { p50: at(0.5), p95: at(0.95), p99: at(0.99), max: at(1) };
}

for (const mode of ["plain", "inline", "sheet", "dense"] as const) {
  const app = await launch({
    app: "benches/comparison/app/src/resize.ts",
    exe,
    window: [760, 520],
    scale: 1,
    env: { SK_DEVTOOLS: "1" },
  });
  try {
    if (Number(await app.eval('document.querySelectorAll(".row").length')) !== 1000) throw Error("Missing rows");
    if (mode === "inline") await app.eval('document.querySelector(".button").style.width = "12vw"');
    if (mode === "sheet" || mode === "dense") {
      const css = mode === "sheet" ? ".button { width: 12vw }" : ".row { padding-left: 2vw }";
      await app.eval(
        `const sheet = document.createElement("style"); sheet.textContent = ${JSON.stringify(css)}; document.head.appendChild(sheet); "ok"`,
      );
    }

    async function sweep(steps: number) {
      await app.eval(`resizeSweep.run(${steps}); "ok"`);
      const until = Date.now() + 120_000;
      while ((await app.eval("String(resizeSweep.done)")) !== "true") {
        if (Date.now() >= until) throw Error("Resize sweep timed out");
        await Bun.sleep(200);
      }
      if (Number(await app.eval("resizeSweep.widths.size")) < 20) throw Error("Window did not follow the sweep");
    }
    await sweep(40);
    await app.send("trace", { op: "start" });
    await sweep(120);
    const trace: { frames: Frame[]; dropped: number } = await app.send("trace", { op: "stop", frames: true });
    const intervals: number[] = JSON.parse(await app.eval("JSON.stringify(resizeSweep.intervals)"));
    const frames = trace.frames.filter((f) => f.draw);
    if (intervals.length !== 120 || frames.length < 110 || trace.dropped) throw Error("Incomplete resize trace");
    const stats = (read: (f: Frame) => number) => distribution(frames.map(read));
    console.log(
      JSON.stringify({
        mode,
        intervals: intervals.length,
        drawFrames: frames.length,
        intervalMs: distribution(intervals),
        over16_67: intervals.filter((ms) => ms > 1000 / 60).length,
        restyledNodes: stats((f) => f.restyle?.nodes ?? 0),
        restyleMs: stats((f) => f.restyle?.ms ?? 0),
        buildMs: stats((f) => f.build?.ms ?? 0),
        layoutRequestMs: stats((f) => f.draw!.layoutReq),
        taffyMs: stats((f) => f.draw!.taffy),
        prepaintMs: stats((f) => f.draw!.prepaint),
        paintMs: stats((f) => f.draw!.paint),
      }),
    );
    await app.expectNoErrors();
  } finally {
    await app.close();
  }
}
