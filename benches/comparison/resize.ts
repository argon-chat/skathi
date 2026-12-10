import { resolve } from "node:path";
import { EXE_SUFFIX, launch, REPO, TARGET } from "../../packages/test/src/index";

const args = process.argv.slice(2);
const win32 = args.includes("--win32");
if (win32 && process.platform !== "win32") throw Error("--win32 requires a Windows host");
const listperf = win32 || args.includes("--listperf");
const rows = listperf ? Number(process.env.SK_SCENARIO ?? "1000") : 1000;
if (!Number.isSafeInteger(rows) || rows < 1) throw Error("Set SK_SCENARIO to a positive list row count");
const exe =
  args.find((arg) => arg !== "--listperf" && arg !== "--win32") ??
  resolve(REPO, "target", TARGET, "release", `sk-app${EXE_SUFFIX}`);
type Frame = {
  dur: number;
  build?: { ms: number };
  restyle?: { ms: number; nodes: number };
  text?: { shapes: number; shapeMs: number };
  draw?: { layoutReq: number; taffy: number; prepaint: number; paint: number };
};

function installResizeSweep(appWindow: { setContentBounds(bounds: { width?: number; height?: number }): void }) {
  const sweep = {
    done: false,
    widths: new Set<number>(),
    heights: new Set<number>(),
    intervals: [] as number[],
    run(steps: number, mode: string) {
      this.done = false;
      this.widths.clear();
      this.heights.clear();
      this.intervals.length = 0;
      let previous: number | undefined;
      let step = 0;
      const header = mode === "style" ? document.querySelector(".h1") : null;
      const advance = () => {
        const now = performance.now();
        if (previous !== undefined) this.intervals.push(now - previous);
        previous = now;
        this.widths.add(innerWidth);
        this.heights.add(innerHeight);
        if (step === steps) {
          this.done = true;
          return;
        }
        const offset = 20 - Math.abs(20 - (step++ % 40));
        if (header) header.classList.toggle("pulse");
        else if (mode === "width") appWindow.setContentBounds({ width: 760 + 4 * offset });
        else if (mode === "height") appWindow.setContentBounds({ height: 520 + offset });
        else appWindow.setContentBounds({ width: 760 + 4 * offset, height: 520 + offset });
        requestAnimationFrame(advance);
      };
      requestAnimationFrame(advance);
    },
  };
  Object.assign(globalThis, { resizeSweep: sweep });
}

function distribution(values: number[]) {
  values.sort((a, b) => a - b);
  const at = (p: number) => values[Math.ceil(values.length * p) - 1];
  return { p50: at(0.5), p95: at(0.95), p99: at(0.99), max: at(1) };
}

const modes = win32
  ? ["win32"]
  : listperf
    ? ["both", "width", "height", "style"]
    : ["plain", "inline", "sheet", "dense"];
for (const mode of modes) {
  const app = await launch({
    app: listperf ? "apps/listperf/src/main.ts" : "benches/comparison/app/src/resize.ts",
    exe,
    window: [760, 520],
    scale: 1,
    env: { SK_DEVTOOLS: "1" },
  });
  try {
    await app.eval(`(${installResizeSweep.toString()})(__SK_WINDOW__.appWindow); "ok"`);
    if (Number(await app.eval('document.querySelectorAll(".row").length')) !== rows)
      throw Error(`Expected ${rows} rows`);
    if (mode === "inline") await app.eval('document.querySelector(".button").style.width = "12vw"');
    if (listperf && mode !== "style") await app.eval('document.querySelector(".h1").style.width = "12vw"');
    if (win32) {
      await app.eval(
        'addEventListener("resize", () => { resizeSweep.widths.add(innerWidth); resizeSweep.heights.add(innerHeight); }); "ok"',
      );
      const child = Bun.spawn(["python", resolve(import.meta.dir, "tools/resize-win32.py"), String(app.pid), "120"], {
        stdout: "pipe",
        stderr: "inherit",
      });
      const [status, output] = await Promise.all([child.exited, new Response(child.stdout).text()]);
      if (status !== 0) throw Error(`Win32 resize driver exited with status ${status}`);
      const samples: unknown = JSON.parse(output);
      if (
        !Array.isArray(samples) ||
        samples.length !== 120 ||
        !samples.every((n): n is number => typeof n === "number" && Number.isFinite(n))
      )
        throw Error("Incomplete Win32 resize sample");
      if (Number(await app.eval("Math.min(resizeSweep.widths.size, resizeSweep.heights.size)")) < 20)
        throw Error("Window did not follow the native sweep");
      console.log(JSON.stringify({ mode, rows, callMs: distribution([...samples]), samples }));
      await app.expectNoErrors();
      continue;
    }
    const css = {
      sheet: ".button { width: 12vw }",
      dense: ".row { padding-left: 2vw }",
      style: ".h1.pulse { opacity: 0.75 }",
    };
    if (mode === "sheet" || mode === "dense" || mode === "style") {
      await app.eval(
        `const sheet = document.createElement("style"); sheet.textContent = ${JSON.stringify(css[mode])}; document.head.appendChild(sheet); "ok"`,
      );
    }

    async function sweep(steps: number) {
      await app.eval(`resizeSweep.run(${steps}, ${JSON.stringify(mode)}); "ok"`);
      const until = Date.now() + 120_000;
      while ((await app.eval("String(resizeSweep.done)")) !== "true") {
        if (Date.now() >= until) throw Error("Resize sweep timed out");
        await Bun.sleep(200);
      }
      const widths = Number(await app.eval("resizeSweep.widths.size"));
      const heights = Number(await app.eval("resizeSweep.heights.size"));
      const minSizes = Math.min(steps - 2, 20);
      if (
        (mode === "height" || mode === "style" ? widths !== 1 : widths < minSizes) ||
        (mode === "width" || mode === "style" ? heights !== 1 : heights < minSizes)
      )
        throw Error("Window did not follow the sweep");
    }
    await sweep(listperf ? 16 : 40);
    await app.send("trace", { op: "start" });
    const steps = listperf ? 80 : 120;
    await sweep(steps);
    const trace: { frames: Frame[]; dropped: number } = await app.send("trace", { op: "stop", frames: true });
    const intervals: number[] = JSON.parse(await app.eval("JSON.stringify(resizeSweep.intervals)"));
    const drawn = trace.frames.filter((f) => f.draw);
    if (intervals.length !== steps || drawn.length < steps - 10 || trace.dropped)
      throw Error("Incomplete resize trace");
    const frames = listperf ? drawn.slice(2, -2) : drawn;
    const slowest = frames.reduce((worst, frame) => (frame.dur > worst.dur ? frame : worst));
    const stats = (read: (f: Frame) => number) => distribution(frames.map(read));
    console.log(
      JSON.stringify({
        mode,
        rows,
        intervals: intervals.length,
        drawFrames: frames.length,
        frameMs: stats((f) => f.dur),
        shapedLines: frames.reduce((count, f) => count + (f.text?.shapes ?? 0), 0),
        slowestFrame: {
          durationMs: slowest.dur,
          layoutRequestMs: slowest.draw!.layoutReq,
          taffyMs: slowest.draw!.taffy,
          shapedLines: slowest.text?.shapes ?? 0,
          shapeMs: slowest.text?.shapeMs ?? 0,
        },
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
