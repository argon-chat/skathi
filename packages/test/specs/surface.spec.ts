import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import {
  EXE_SUFFIX,
  launch,
  MACOS,
  readPng,
  REPO,
  SCREENSHOTS,
  TARGET,
  WINDOWS,
  WORK_DIR,
  type Bounds,
  type SkApp,
} from "../src/index";
import { requires, usesWarp, videoBridge } from "./_capabilities";

const missingVideo = await videoBridge();

const EXE = join(REPO, "target", TARGET, "debug", "examples", `surface${EXE_SUFFIX}`);
const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "surface"], {
  cwd: REPO,
  encoding: "utf8",
  timeout: 900_000,
  windowsHide: true,
});
if (build.status !== 0) throw new Error(`building the surface example failed:\n${build.stderr}`);

const open = (label: string, env?: Record<string, string>) =>
  launch({
    app: "packages/test/fixtures/surface/src/main.ts",
    exe: EXE,
    window: [720, 540],
    label,
    ...(env ? { env } : {}),
  });
const app = await open("surface");
afterAll(() => app.close());
const scale = Number(await app.eval("devicePixelRatio"));
const warp = await usesWarp(app);
if (WINDOWS) console.log("Surface renderer", await app.eval("__sk_std.diagnostics.context().gpu"));

const T = 60_000;
type Rgb = [number, number, number];
type Stats = {
  presented: number;
  shown: number;
  width: number;
  height: number;
  visible: boolean;
  dynamicRangeLimit: string;
  contentHeadroom: number;
  display: {
    known: boolean;
    hdr: boolean;
    hdrCapable: boolean | null;
    headroom: number;
    potentialHeadroom: number;
    outputHeadroom: number;
    outputHdr: boolean;
    refreshHz: number | null;
  };
};

/** `appHost.call(name, ...args)` in `on`'s page; its settled value. */
async function callOn(on: SkApp, name: string, ...args: unknown[]): Promise<unknown> {
  await on.eval(
    `globalThis.__sv = undefined; globalThis.hostCall(${JSON.stringify(name)}, ...${JSON.stringify(args)}).then(` +
      `v => { globalThis.__sv = JSON.stringify({ ok: v }); }, e => { globalThis.__sv = JSON.stringify({ err: String(e && e.message) }); }); 0`,
  );
  const until = Date.now() + 20_000;
  while (Date.now() < until) {
    const raw = await on.eval("globalThis.__sv === undefined ? '' : globalThis.__sv");
    if (raw) {
      const settled = JSON.parse(String(raw)) as { ok?: unknown; err?: string };
      if (settled.err !== undefined) throw new Error(`${name}: ${settled.err}`);
      return settled.ok;
    }
    await Bun.sleep(30);
  }
  throw new Error(`${name} never settled`);
}

const call = (name: string, ...args: unknown[]) => callOn(app, name, ...args);

const stats = (name: string) => call("stats", name) as Promise<Stats>;

type WindowDisplay = Pick<Stats["display"], "known" | "hdr" | "hdrCapable" | "potentialHeadroom" | "outputHdr">;
const wantsHdr = (d: WindowDisplay | null) => !!d && d.hdr && d.potentialHeadroom > 1;
const displayFor = (on: SkApp, id: number) => callOn(on, "displayFor", id) as Promise<WindowDisplay | null>;

async function mainWindowId(on: SkApp) {
  const { windows } = (await on.send("windows")) as { windows: { id: number; kind: string }[] };
  return windows.find((w) => w.kind !== "popout")!.id;
}

async function until<V>(read: () => Promise<V>, ok: (v: V) => boolean, ms = 5_000): Promise<V> {
  const deadline = Date.now() + ms;
  let v = await read();
  while (!ok(v) && Date.now() < deadline) {
    await Bun.sleep(50);
    v = await read();
  }
  return v;
}

const box = async (selector: string): Promise<Bounds> => {
  const b = (await app.query(selector)).nodes[0]?.bounds;
  if (!b) throw new Error(`${selector} has no box`);
  return b;
};

const shoot = async () => {
  const shot = readPng(await app.screenshot());
  return (x: number, y: number): Rgb => shot.at(Math.floor((x + 0.5) * scale), Math.floor((y + 0.5) * scale));
};

const near = (got: Rgb, want: Rgb, by = 3) => got.every((c, i) => Math.abs(c - want[i]!) <= by);
const WHITE: Rgb = [255, 255, 255];

test.skipIf(!SCREENSHOTS)(
  "native frame sampling inherits, sharpens video and preserves pixel-art edges",
  async () => {
    await app.eval(`
    const wrap = document.createElement("div");
    wrap.id = "filter-wrap";
    wrap.style.cssText = "position:absolute;left:4px;top:4px;width:64px;height:16px;background:white;z-index:100";
    const frame = document.createElement("sk-surface");
    frame.id = "filter-frame"; frame.setAttribute("name","filter-frame");
    frame.style.cssText = "width:64px;height:16px;object-fit:fill";
    wrap.appendChild(frame); document.body.appendChild(wrap);
  `);
    try {
      const levels = [32, 32, 32, 224, 224, 224, 32, 32];
      await call(
        "present",
        "filter-frame",
        "pixels",
        levels.flatMap((v) => [v, v, v, 255]),
        levels.length,
        1,
      );
      const frame = await box("#filter-frame");
      const row = async () => {
        const shot = readPng(await app.screenshot());
        const start = Math.round(frame.x * scale);
        const width = Math.round((frame.x + frame.w) * scale) - start;
        const y = Math.round((frame.y + frame.h / 2) * scale);
        return Array.from({ length: width }, (_, x) => shot.at(start + x, y));
      };
      const maxError = (pixels: Rgb[], nearest: boolean) =>
        Math.max(
          ...pixels.map(([r], x) => {
            const p = ((x + 0.5) * levels.length) / pixels.length - 0.5;
            const i = Math.floor(p),
              t = p - i;
            const sample = (j: number) => levels[Math.max(0, Math.min(levels.length - 1, j))]!;
            const a = sample(i - 1),
              b = sample(i),
              c = sample(i + 1),
              d = sample(i + 2);
            const cubic = b + 0.5 * t * (c - a + t * (2 * a - 5 * b + 4 * c - d + t * (3 * b - 3 * c + d - a)));
            const expected = nearest
              ? sample(Math.floor(p + 0.5))
              : Math.min(Math.max(b, c), Math.max(Math.min(b, c), cubic));
            return Math.abs(r - expected);
          }),
        );
      for (const mode of ["auto", "pixelated"]) {
        await app.eval(`document.getElementById("filter-wrap").style.setProperty("image-rendering", "${mode}")`);
        expect(
          await until(
            () =>
              app.eval(`(() => {
              const cs = getComputedStyle(document.getElementById("filter-frame"));
              const names = Array.from({ length: cs.length }, (_, i) => cs.item(i));
              return [cs.getPropertyValue("image-rendering"), cs.imageRendering, names.filter(n => n === "image-rendering").length].join(",");
            })()`),
            (v) => v === `${mode},${mode},1`,
          ),
        ).toBe(`${mode},${mode},1`);
        expect(
          await until(
            async () => maxError(await row(), mode === "pixelated"),
            (error) => error <= 3,
          ),
        ).toBeLessThanOrEqual(3);
      }
      await app.eval('document.getElementById("filter-frame").style.setProperty("image-rendering", "auto")');
      const width = (await row()).length;
      const height = Math.round((width * frame.h) / frame.w);
      const sourceRow = Array.from({ length: width }, (_, x) => (x * 43 + 17) % 256);
      const nativePixels = Array.from({ length: height }, () => sourceRow.flatMap((v) => [v, v, v, 255])).flat();
      await call("present", "filter-frame", "pixels", nativePixels, width, height);
      expect(
        await until(
          async () => (await row()).every(([r, g, b], x) => r === sourceRow[x] && g === r && b === r),
          (ok) => ok,
        ),
      ).toBe(true);
      const wideRow = Array.from({ length: width * 2 }, (_, x) => (x * 73 + 31) % 256);
      await call(
        "present",
        "filter-frame",
        "pixels",
        Array.from({ length: height * 2 }, () => wideRow.flatMap((v) => [v, v, v, 255])).flat(),
        width * 2,
        height * 2,
      );
      const downscaled = (actual: Rgb[]) =>
        actual.every(([r], x) => Math.abs(r - (wideRow[2 * x]! + wideRow[2 * x + 1]!) / 2) <= 2);
      expect(
        await until(
          async () => downscaled(await row()),
          (ok) => ok,
        ),
      ).toBe(true);
      // Transparent red beside opaque green must carry no red into the green edge.
      await call("present", "filter-frame", "pixels", [0, 0, 255, 0, 0, 255, 0, 255], 2, 1);
      const correctAlpha = (pixels: Rgb[]) =>
        pixels.some(([r, g, b]) => r > 30 && r < 220 && g >= 250 && Math.abs(r - b) < 4);
      expect(
        await until(
          async () => correctAlpha(await row()),
          (ok) => ok,
        ),
      ).toBe(true);
    } finally {
      await app.eval('document.getElementById("filter-wrap")?.remove()');
    }
  },
  T,
);

// gpui's Linux backend has no render_to_image: there the pixel checks are skipped.
requires(missingVideo, test.skipIf(!SCREENSHOTS))(
  "frames from each path fill their element under object-fit, radius and z-order",
  async () => {
    // [b, g, r, a]
    await call("present", "fill", "bgra", [255, 0, 0, 255], 32, 32);
    await call("present", "contain", "texture", [0, 0, 255, 255], 50, 50);
    await call("present", "round", "shared", [0, 160, 0, 255], 64, 64);
    for (const name of ["fill", "contain", "round"])
      await until(
        () => stats(name),
        (s) => s.shown === 1,
      );

    const fill = await box("#fill");
    const contain = await box("#contain");
    const round = await box("#round");
    const px = await shoot();
    expect(px(fill.x + fill.w - 10, fill.y + fill.h - 10)).toEqual([0, 0, 255]);
    expect(px(fill.x + 10, fill.y + 10), "the box above it wins").toEqual(WHITE);
    expect(px(contain.x + contain.w / 2, contain.y + contain.h / 2)).toEqual([255, 0, 0]);
    expect(px(contain.x + 10, contain.y + contain.h / 2), "contain letterboxes a square").toEqual(WHITE);
    expect(near(px(round.x + round.w / 2, round.y + round.h / 2), [0, 160, 0])).toBe(true);
    expect(px(round.x + 3, round.y + 3), "the radius clips the corner").toEqual(WHITE);

    const events = (await app.eval("globalThis.surfaceEvents.join('|')")) as string;
    const s = await stats("fill");
    expect(s.width / fill.w).toBeCloseTo(s.height / fill.h, 2);
    expect(events).toContain(`fill:resize:${s.width}x${s.height}@`);
    expect(events).toContain("fill:ready:32x32");
    expect(events).toContain("contain:ready:50x50");
    expect(events).toContain("round:ready:64x64");
  },
  T,
);

test.skipIf(!WINDOWS || process.env.SK_GPU_SHARED === "0")(
  "a hidden wgpu surface retains the latest target after the producer drops it",
  async () => {
    await app.eval(`
      const el = document.createElement("sk-surface");
      el.id = "wgpu-target";
      el.setAttribute("name", "wgpu-target");
      el.style.cssText = "position:absolute;left:8px;top:8px;width:32px;height:32px;display:none;z-index:100";
      document.body.appendChild(el);
    `);
    try {
      await call("present", "wgpu-target", "wgpu", [0, 0, 255, 255], 8, 8);
      await call("present", "wgpu-target", "wgpu", [255, 128, 0, 255], 16, 16);
      expect(await stats("wgpu-target")).toMatchObject({ presented: 2, shown: 0, visible: false });
      await app.eval('document.getElementById("wgpu-target").style.display = "flex"');
      const shown = await until(
        () => stats("wgpu-target"),
        (s) => s.shown === 1,
      );
      expect(shown).toMatchObject({ presented: 2, shown: 1, visible: true });
      if (SCREENSHOTS) {
        const b = await box("#wgpu-target");
        expect(near((await shoot())(b.x + b.w / 2, b.y + b.h / 2), [0, 128, 255])).toBe(true);
      }
      await call("present", "wgpu-target", "wgpu-rgba16f", [4, 0.2159, 0, 1], 16, 16);
      const half = await until(
        () => stats("wgpu-target"),
        (s) => s.shown === 2 && s.display.outputHdr === wantsHdr(s.display),
      );
      expect(half.shown).toBe(2);
      expect(half.display.outputHdr).toBe(wantsHdr(half.display));
      if (SCREENSHOTS) {
        const b = await box("#wgpu-target");
        expect(near((await shoot())(b.x + b.w / 2, b.y + b.h / 2), [255, 128, 0])).toBe(true);
      }
    } finally {
      await app.eval('document.getElementById("wgpu-target").remove()');
      await call("clear", "wgpu-target");
    }
  },
  T,
);

test(
  "a hidden element takes no frames and shows the latest once it is shown",
  async () => {
    for (const color of [
      [0, 0, 0, 255],
      [255, 255, 0, 255],
    ])
      await call("present", "hidden", "bgra", color, 8, 8);
    await Bun.sleep(300);
    expect(await stats("hidden")).toMatchObject({ presented: 2, shown: 0, visible: false });

    await app.eval("globalThis.showHidden()");
    const shown = await until(
      () => stats("hidden"),
      (s) => s.shown === 1,
    );
    expect(shown).toMatchObject({ presented: 2, shown: 1, visible: true });
    if (!SCREENSHOTS) return;
    const b = await box("#hidden");
    expect((await shoot())(b.x + b.w / 2, b.y + b.h / 2)).toEqual([0, 255, 255]);
  },
  T,
);

requires(missingVideo)(
  "a producer thread renders at the painted size, frame after frame",
  async () => {
    await call("animate", "live");
    const s = await until(
      () => stats("live"),
      (v) => v.shown >= 3,
    );
    expect(s.shown).toBeGreaterThanOrEqual(3);
    expect(await app.eval("globalThis.surfaceEvents.join('|')")).toContain(`live:ready:${s.width}x${s.height}`);
    if (!SCREENSHOTS) return;
    const b = await box("#live");
    const first = (await shoot())(b.x + b.w / 2, b.y + b.h / 2);
    const moved = await until(shoot, (p) => !near(p(b.x + b.w / 2, b.y + b.h / 2), first), 3_000);
    expect(near(moved(b.x + b.w / 2, b.y + b.h / 2), first)).toBe(false);
  },
  T,
);

/** Presents each `[b, g, r, a]` frame in the mode its element is named after, and checks it fills its box. */
async function handOver(colors: Record<string, [number, number, number, number]>, tolerance = 3) {
  for (const [name, color] of Object.entries(colors)) await call("present", name, name, color, 48, 32);
  for (const name of Object.keys(colors))
    await until(
      () => stats(name),
      (s) => s.shown === 1,
    );
  const px = await shoot();
  for (const [name, [b, g, r]] of Object.entries(colors)) {
    const at = await box(`#${name}`);
    expect(near(px(at.x + at.w / 2, at.y + at.h / 2), [r, g, b], tolerance), name).toBe(true);
    expect(near(px(at.x + 4, at.y + 4), [r, g, b], tolerance), `${name} fills its box`).toBe(true);
  }
  const events = (await app.eval("globalThis.surfaceEvents.join('|')")) as string;
  for (const name of Object.keys(colors)) expect(events).toContain(`${name}:ready:48x32`);
}

test.skipIf(!WINDOWS)(
  "D3D12 producers on the renderer's device and on their own, and a D3D11 fence, hand frames over",
  async () => {
    // Each mode waits on the CPU until the surface released its texture (or fence value 2).
    await handOver({
      d3d12: [255, 0, 255, 255],
      "d3d12-shared": [0, 128, 255, 255],
      "d3d11-fence": [64, 192, 0, 255],
    });
  },
  T,
);

test.skipIf(!MACOS)(
  "Metal textures, IOSurfaces and CVPixelBuffers hand frames over",
  async () => {
    // metal and iosurface wait on the CPU until the surface signalled their release value.
    await handOver({
      metal: [255, 0, 255, 255],
      iosurface: [0, 128, 255, 255],
      "mach-port": [64, 192, 0, 255],
      "cv-bgra": [200, 40, 90, 255],
    });
    // 4:2:0 video range rounds each channel a little.
    await handOver({ "cv-nv12": [40, 160, 220, 255] }, 6);
  },
  T,
);

/**
 * Presents linear half-float frames in the mode each element is named after, alternating two colours: values above
 * 1.0 clamp and the rest go through the exact sRGB curve, so they show as these 8-bit colours.
 */
async function handOverHalf(names: string[]) {
  const colors: [[number, number, number, number], Rgb][] = [
    [
      [4.0, 0.2159, 0.0, 1.0],
      [255, 128, 0],
    ],
    [
      [0.05, 0.5, 1.5, 1.0],
      [63, 188, 255],
    ],
  ];
  for (const [i, name] of names.entries()) await call("present", name, name, colors[i % 2]![0], 48, 32);
  for (const name of names)
    await until(
      () => stats(name),
      (s) => s.shown === 1,
    );
  const px = await shoot();
  for (const [i, name] of names.entries()) {
    const at = await box(`#${name}`);
    expect(px(at.x + at.w / 2, at.y + at.h / 2), name).toEqual(colors[i % 2]![1]);
  }
  const events = (await app.eval("globalThis.surfaceEvents.join('|')")) as string;
  for (const name of names) expect(events).toContain(`${name}:ready:48x32`);
  // A visible half-float surface that may pass SDR white puts the window in HDR, and both sides hear it.
  // macOS keeps the current headroom at 1.0 until a window asks for EDR, so this goes by the potential one.
  const first = names[0]!;
  const wanted = (s: Stats) => s.display.hdr && s.display.potentialHeadroom > 1;
  const s = await until(
    () => stats(first),
    (s) => s.display.outputHdr === wanted(s),
  );
  expect(s.dynamicRangeLimit).toBe("no-limit");
  expect(s.display.outputHdr).toBe(wanted(s));
  const heard = ((await app.eval("globalThis.surfaceEvents.join('|')")) as string)
    .split("|")
    .filter((e) => e.startsWith(`${first}:display:`));
  expect(heard.at(-1)).toEndWith(`:${s.display.outputHdr}`);
}

requires(missingVideo, test.skipIf(!WINDOWS))(
  "half-float frames from the CPU, D3D11, keyed-mutex, D3D12 and shared D3D12 paths show clamped through the sRGB curve",
  async () => {
    await handOverHalf(["cpu-rgba16f", "texture-rgba16f", "shared-rgba16f", "d3d12-rgba16f", "d3d12-shared-rgba16f"]);
  },
  T,
);

test.skipIf(!MACOS)(
  "half-float Metal textures, RGhA IOSurfaces and CVPixelBuffers show clamped through the sRGB curve",
  async () => {
    await handOverHalf(["cpu-rgba16f", "metal-rgba16f", "iosurface-rgba16f", "cv-rgha"]);
  },
  T,
);

test.skipIf(!WINDOWS && !MACOS)(
  "the display an element is on reaches the producer and the element alike",
  async () => {
    const s = await until(
      () => stats("contain"),
      (s) => s.display.known,
    );
    expect(s.display.headroom).toBeGreaterThanOrEqual(1);
    expect(s.display.refreshHz).toBeGreaterThan(0);
    const events = await until(
      () => app.eval("globalThis.surfaceEvents.join('|')") as Promise<string>,
      (e) => e.includes("contain:display:"),
    );
    const [, headroom, refresh, capable] = /contain:display:([\d.]+):([\d.]+):(true|false|null):/.exec(events)!;
    expect(Number(headroom)).toBeCloseTo(s.display.headroom, 2);
    expect(Number(refresh)).toBeCloseTo(s.display.refreshHz!, 2);
    expect(capable).toBe(String(s.display.hdrCapable));
    await app.eval("getScreenDetails().then(d => { globalThis.surfaceScreens = d; }); 0");
    const current = await until(
      () => app.eval("globalThis.surfaceScreens ? String(surfaceScreens.currentScreen.hdrCapable) : ''"),
      (v) => v !== "",
    );
    expect(current).toBe(capable);
    if (MACOS) expect(s.display.hdrCapable).toBe(s.display.potentialHeadroom > 1);
  },
  T,
);

type Feedback = {
  presents: number;
  events: number;
  inOrder: boolean;
  exactlyOnce: boolean;
  presented: number;
  superseded: number;
  hidden: number;
  exact: number;
  cadence: number[];
  playbackCadence: number[];
  pauseToShownMs: number[];
  busy: number;
  shown: number;
  error: string | null;
  visibleLate: number;
  deviceLost: number;
  /** When each `SurfaceEvent::DeviceLost` arrived, `monotonic_ns`. */
  lostAt: number[];
  /** When each `SurfaceEvent::DeviceReady` arrived, and the device's generation then. */
  readyAt: [number, number][];
  /** When each present began, and whether it was taken. */
  attempts: [number, boolean][];
  /** When each frame dropped as hidden was presented. */
  hiddenAt: number[];
};

type Producer = {
  name: string;
  source: "bgra" | "d3d12" | "d3d12-rgba16f" | "shared";
  ring: number;
  on?: SkApp;
};

async function feedback(
  fps: number,
  ms: number,
  paced: boolean,
  during?: () => Promise<void>,
  { name, source, ring, on = app }: Producer = { name: "feedback", source: "bgra", ring: 3 },
): Promise<Feedback> {
  await callOn(on, "feedbackStart", name, fps, paced, source, ring);
  await Bun.sleep(ms);
  if (during) await during();
  const f = (await callOn(on, "feedbackStop", name)) as Feedback;
  expect(f.error).toBeNull();
  return f;
}

test.skipIf(!MACOS)(
  "macOS surface playback and the first frame after a pause use the window's pacing policy",
  async () => {
    async function measure(host: SkApp, lowLatencySurface: boolean) {
      const info = await until(
        () => callOn(host, "stats", "feedback") as Promise<Stats>,
        (value) => value.visible && !!value.display.refreshHz,
      );
      expect(info.visible).toBe(true);
      for (const fps of [24, 60]) {
        await callOn(host, "feedbackStart", "feedback", fps, true, "bgra", 3, 64, 64, fps / 2);
        await Bun.sleep(2300);
        const f = (await callOn(host, "feedbackStop", "feedback")) as Feedback;
        expect(f.exactlyOnce).toBe(true);
        expect(f.inOrder).toBe(true);
        expect(f.playbackCadence.length).toBeGreaterThan(0);
        const refreshes = info.display.refreshHz! / fps;
        const onTime = f.playbackCadence.filter((n) => n === Math.floor(refreshes) || n === Math.ceil(refreshes));
        console.log(
          JSON.stringify({
            lowLatencySurface,
            fps,
            refreshHz: info.display.refreshHz,
            onTime: onTime.length,
            playbackIntervals: f.playbackCadence.length,
            pauseToShownMs: f.pauseToShownMs,
          }),
        );
      }
    }
    await measure(app, false);
    const copy = mkdtempSync(join(WORK_DIR, "surface-pacing-"));
    let hybrid: SkApp | undefined;
    try {
      cpSync(join(REPO, "packages/test/fixtures/surface"), copy, { recursive: true });
      const config = join(copy, "sk.config.json");
      const settings = JSON.parse(readFileSync(config, "utf8")) as { window: { lowLatencySurface?: boolean } };
      settings.window.lowLatencySurface = true;
      writeFileSync(config, JSON.stringify(settings));
      hybrid = await launch({
        app: relative(REPO, join(copy, "src/main.ts")).replaceAll("\\", "/"),
        exe: EXE,
        window: [720, 540],
        label: "surface-pacing",
        env: { SK_LOG: "gpui_platform_macos::surface_pacing=trace" },
      });
      await measure(hybrid, true);
      const trace = readFileSync(hybrid.hostLog, "utf8");
      expect(trace).toContain("ready Immediate");
      expect(trace).toContain("ready DisplayLink");
    } finally {
      await hybrid?.close();
      rmSync(copy, { recursive: true, force: true });
    }
  },
  T,
);

test.skipIf(!WINDOWS)(
  "every presented frame resolves exactly once, in order, on the refresh it was shown",
  async () => {
    // Paced to the display clock, as a display-synced player is.
    const f = await feedback(24, 2_000, true);
    const { refreshHz } = (await stats("feedback")).display;
    console.log(`24 fps on ${refreshHz} Hz, ${f.exact}/${f.presented} exact; refreshes held: ${f.cadence.join(" ")}`);
    expect(f.presents).toBeGreaterThan(30);
    expect(f.exactlyOnce).toBe(true);
    expect(f.inOrder).toBe(true);
    expect(f.presented + f.superseded).toBe(f.presents);
    expect(f.cadence).toHaveLength(f.presented - 1);
    expect(f.presented).toBeGreaterThan(f.presents * (warp ? 0.25 : 0.9));
    const per = refreshHz! / 24;
    if (warp) {
      // Software rasterization shows single frames late, but the frames still span the time they were paced to.
      const refreshes = f.cadence.reduce((sum, n) => sum + n, 0);
      expect(refreshes / (f.presents * per)).toBeWithin(0.7, 1.4);
    } else {
      const steady = f.cadence.filter((n) => n >= Math.floor(per) && n <= Math.ceil(per));
      expect(steady.length).toBeGreaterThan(f.cadence.length * 0.8);
    }
  },
  T,
);

type Phase = { count: number; p05: number; p50: number; p95: number };

test.skipIf(!WINDOWS)(
  "at 24 presents a second the tick stays on the vblank",
  async () => {
    await call("phaseStart", "feedback");
    const f = await feedback(24, 4_000, true);
    const phase = (await call("phaseStop", "feedback")) as Phase;
    const { refreshHz } = (await stats("feedback")).display;
    console.log(
      `24 fps on ${refreshHz} Hz: ${phase.count} ticks wrote a frame, at ${phase.p05.toFixed(2)}-` +
        `${phase.p95.toFixed(2)} of the refresh after its vblank (p05-p95), median ${phase.p50.toFixed(2)}`,
    );
    expect(f.exactlyOnce).toBe(true);
    expect(f.inOrder).toBe(true);
    expect(phase.count).toBeGreaterThan(warp ? 20 : 60);
    expect(phase.count).toBeGreaterThan(f.shown * 0.8);
    expect(phase.p95 - phase.p05).toBeLessThan(warp ? 0.95 : 0.3);
  },
  T,
);

test.skipIf(!WINDOWS)(
  "frames presented faster than the display refreshes are superseded",
  async () => {
    const f = await feedback(1_000, 1_000, false);
    expect(f.exactlyOnce).toBe(true);
    expect(f.inOrder).toBe(true);
    expect(f.superseded).toBeGreaterThan(f.presents / 2);
    expect(f.presented).toBeGreaterThan(0);
  },
  T,
);

test.skipIf(!WINDOWS)(
  "a D3D12 producer that outruns the display still shows a new frame on most refreshes",
  async () => {
    const ring: Producer = { name: "ring", source: "d3d12", ring: 3 };
    const s = await until(
      () => stats("ring"),
      (s) => s.visible && s.display.known,
    );
    const hz = s.display.refreshHz!;
    for (const fps of [0, hz * 1.01]) {
      const f = await feedback(fps, 2_000, false, undefined, ring);
      const perRefresh = f.shown / (hz * 2);
      console.log(
        `${fps ? fps.toFixed(1) : "unthrottled"} presents/s on ${hz} Hz: ${f.presents} presents, ${f.shown} shown ` +
          `(${perRefresh.toFixed(2)} a refresh), ${f.presented} presented, ${f.superseded} superseded, ${f.busy} busy`,
      );
      expect(f.exactlyOnce).toBe(true);
      expect(f.inOrder).toBe(true);
      expect(f.lostAt).toHaveLength(0);
      expect(f.presented + f.superseded).toBe(f.presents);
      const minimum = warp ? 6 / hz : 0.5;
      expect(perRefresh).toBeGreaterThan(minimum);
      expect(f.presented).toBeGreaterThan(hz * 2 * minimum);
    }
  },
  T,
);

test.skipIf(!WINDOWS)(
  "a ring of five half-float textures presented as fast as it goes never leaves the surface busy",
  async () => {
    const ring: Producer = { name: "ring", source: "d3d12-rgba16f", ring: 5 };
    const flood = await feedback(0, 1_000, false, undefined, ring);
    const paced = await feedback(60, 1_000, false, undefined, ring);
    const { display } = await stats("ring");
    console.log(
      `HDR output ${display.outputHdr}: flood ${flood.presents} presents, ${flood.busy} busy, ${flood.shown} shown; ` +
        `60 fps ${paced.presents} presents, ${paced.busy} busy, ${paced.shown} shown`,
    );
    // At 60 fps the CPU may still be overloaded. Check recovery below its draw rate.
    const samples = [flood, paced];
    if (warp) samples.push(await feedback(4, 2_500, false, undefined, ring));
    for (const f of samples) {
      expect(f.shown).toBeGreaterThan(0);
      expect(f.exactlyOnce).toBe(true);
      expect(f.inOrder).toBe(true);
      expect(f.lostAt).toHaveLength(0);
      expect(f.presented + f.superseded).toBe(f.presents);
    }
    const recovered = samples.at(-1)!;
    expect(recovered.busy).toBe(0);
    expect(recovered.presented).toBeGreaterThan(recovered.presents * 0.9);
  },
  T,
);

test.skipIf(!WINDOWS)(
  "a stall in the middle of a page scroll is counted as missed refreshes, and time off screen is not",
  async () => {
    const { dlopen, FFIType } = await import("bun:ffi");
    const user32 = dlopen("user32.dll", {
      ShowWindow: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i32 },
    });
    const hwnd = await app.hwnd();
    const refreshHz = (await stats("feedback")).display.refreshHz ?? 60;
    const refreshes = (ms: number) => (ms * refreshHz) / 1_000;
    type Frames = { shown: number; dropped: number; missed: number; most: number; unseen: number };
    const watched = async (during: () => Promise<unknown>) => {
      await call("windowFramesStart");
      await during();
      return (await call("windowFramesStop")) as Frames;
    };
    await app.eval(`
      const box = document.createElement("div");
      box.id = "glide";
      // A scrollbar that fades asks for frames of its own.
      box.style.cssText =
        "position:absolute;right:0;top:0;width:60px;height:60px;overflow:auto;scrollbar-width:none;z-index:100";
      const page = document.createElement("div");
      page.style.cssText = "height:4000px;background:linear-gradient(red,blue)";
      page.textContent = "0";
      box.append(page);
      document.body.append(box);
      __SK_WINDOW__.appWindow.alwaysOnTop = true;
      0`);
    try {
      await Bun.sleep(300);
      const stalled = await watched(async () => {
        await app.eval(`
          document.getElementById("glide").scrollTo({ top: 3000, behavior: "smooth" });
          setTimeout(() => { const from = performance.now(); while (performance.now() - from < 400); }, 150);
          0`);
        await Bun.sleep(1_000);
      });
      console.log("a 400 ms stall in a glide:", JSON.stringify(stalled), `at ${refreshHz} Hz`);
      expect(stalled.unseen).toBe(0);
      // On a slow GPU the frames queued before the stall are still shown during it.
      expect(stalled.most).toBeGreaterThan(refreshes(400) * 0.5);

      const minimised = await watched(async () => {
        await app.eval(`
          const text = document.querySelector("#glide > div");
          globalThis.__ticks = setInterval(() => { text.textContent = String(performance.now()); }, 40);
          0`);
        await Bun.sleep(300);
        user32.symbols.ShowWindow(hwnd, 7 /* SW_SHOWMINNOACTIVE */);
        await Bun.sleep(1_500);
        user32.symbols.ShowWindow(hwnd, 4 /* SW_SHOWNOACTIVATE */);
        await Bun.sleep(700);
      });
      console.log("1.5 s minimised:", JSON.stringify(minimised));
      expect(minimised.shown).toBeGreaterThan(5);
      expect(minimised.most).toBeLessThan(refreshes(1_500) * 0.5);
    } finally {
      user32.symbols.ShowWindow(hwnd, 4 /* SW_SHOWNOACTIVATE */);
      user32.close();
      await app.eval(`
        clearInterval(globalThis.__ticks);
        document.getElementById("glide").remove();
        __SK_WINDOW__.appWindow.alwaysOnTop = false;
        0`);
    }
  },
  T,
);

test.skipIf(!WINDOWS)(
  "frames presented while the window is minimised are dropped as hidden",
  async () => {
    const { dlopen, FFIType } = await import("bun:ffi");
    const user32 = dlopen("user32.dll", {
      ShowWindow: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i32 },
      IsIconic: { args: [FFIType.u64], returns: FFIType.i32 },
    });
    const hwnd = await app.hwnd();
    try {
      const f = await feedback(60, 300, false, async () => {
        await app.eval("__sk_window_verb('minimize'); 'ok'");
        const by = Date.now() + 10_000;
        while (user32.symbols.IsIconic(hwnd) === 0 && Date.now() < by) await Bun.sleep(50);
        expect(user32.symbols.IsIconic(hwnd)).not.toBe(0);
        await Bun.sleep(500);
      });
      expect(f.exactlyOnce).toBe(true);
      expect(f.inOrder).toBe(true);
      console.log(
        `minimised: ${f.hidden} hidden, ${f.visibleLate} presented after one was hidden while info().visible lagged`,
      );
      expect(f.presented).toBeGreaterThan(0);
      expect(f.hidden).toBeGreaterThan(10);
      expect(f.visibleLate).toBeLessThan(3);
    } finally {
      user32.symbols.ShowWindow(hwnd, 4 /* SW_SHOWNOACTIVATE */);
      user32.close();
    }
    await until(
      () => stats("feedback"),
      (s) => s.visible,
    );
  },
  T,
);

async function showForOcclusion(watched: SkApp) {
  // An unrelated window can otherwise cover the surface again when it is restored without activation.
  await watched.eval("__SK_WINDOW__.appWindow.alwaysOnTop = true");
  const shown = await until(
    () => callOn(watched, "stats", "feedback") as Promise<Stats>,
    (s) => s.visible,
    2_000,
  );
  expect(shown.visible, "The surface must be visible before covering it. Keep the display on and unlocked.").toBe(true);
}

test.skipIf(!WINDOWS)(
  "frames under a topmost window that does not take the foreground are dropped as hidden",
  async () => {
    const { dlopen, FFIType, ptr } = await import("bun:ffi");
    const user32 = dlopen("user32.dll", {
      CreateWindowExW: {
        args: [
          FFIType.u32,
          FFIType.ptr,
          FFIType.ptr,
          FFIType.u32,
          FFIType.i32,
          FFIType.i32,
          FFIType.i32,
          FFIType.i32,
          FFIType.u64,
          FFIType.u64,
          FFIType.u64,
          FFIType.ptr,
        ],
        returns: FFIType.u64,
      },
      ShowWindow: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i32 },
      DestroyWindow: { args: [FFIType.u64], returns: FFIType.i32 },
      GetWindowRect: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
      GetForegroundWindow: { args: [], returns: FFIType.u64 },
    });
    // Occlusion is off in test hosts unless asked for.
    const watched = await open("surface-occlusion", { SK_OCCLUSION: "1" });
    let cover = 0n;
    try {
      const ring: Producer = { name: "feedback", source: "bgra", ring: 3, on: watched };
      const hwnd = await watched.hwnd();
      await showForOcclusion(watched);
      const before = await feedback(60, 600, false, undefined, ring);
      const rect = new Int32Array(4);
      user32.symbols.GetWindowRect(hwnd, ptr(rect));
      const [left, top, right, bottom] = rect;
      const foreground = user32.symbols.GetForegroundWindow();
      // WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP: shown without activation.
      cover = BigInt(
        user32.symbols.CreateWindowExW(
          0x0800_0088,
          ptr(Buffer.from("STATIC\0", "utf16le")),
          null,
          0x8000_0000,
          left! - 8,
          top! - 8,
          right! - left! + 16,
          bottom! - top! + 16,
          0n,
          0n,
          0n,
          null,
        ),
      );
      expect(cover).not.toBe(0n);
      user32.symbols.ShowWindow(cover, 4 /* SW_SHOWNOACTIVATE */);
      expect(user32.symbols.GetForegroundWindow(), "the cover took no foreground").toBe(foreground);
      const covered = await feedback(60, 1_500, false, undefined, ring);
      console.log(
        `before the cover: ${before.presented} presented, ${before.hidden} hidden of ${before.presents}; ` +
          `covered: ${covered.presented} presented, ${covered.hidden} hidden of ${covered.presents}`,
      );
      expect(before.exactlyOnce).toBe(true);
      expect(before.inOrder).toBe(true);
      expect(before.hidden).toBe(0);
      expect(before.presented).toBeGreaterThan(before.presents * (warp ? 0.1 : 0.5));
      expect(covered.inOrder).toBe(true);
      expect(covered.exactlyOnce).toBe(true);
      expect(covered.hidden).toBeGreaterThan(covered.presents * 0.8);
      expect((await callOn(watched, "stats", "feedback")) as Stats).toMatchObject({ visible: false });
    } finally {
      if (cover) user32.symbols.DestroyWindow(cover);
      user32.close();
      await watched.close();
    }
  },
  T,
);

test.skipIf(!WINDOWS)(
  "frames show again within a few refreshes of a restore or of the cover going away",
  async () => {
    const { dlopen, FFIType, ptr } = await import("bun:ffi");
    const user32 = dlopen("user32.dll", {
      CreateWindowExW: {
        args: [
          FFIType.u32,
          FFIType.ptr,
          FFIType.ptr,
          FFIType.u32,
          FFIType.i32,
          FFIType.i32,
          FFIType.i32,
          FFIType.i32,
          FFIType.u64,
          FFIType.u64,
          FFIType.u64,
          FFIType.ptr,
        ],
        returns: FFIType.u64,
      },
      ShowWindow: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i32 },
      DestroyWindow: { args: [FFIType.u64], returns: FFIType.i32 },
      GetWindowRect: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
      IsIconic: { args: [FFIType.u64], returns: FFIType.i32 },
    });
    const kernel32 = dlopen("kernel32.dll", {
      QueryPerformanceCounter: { args: [FFIType.ptr], returns: FFIType.i32 },
      QueryPerformanceFrequency: { args: [FFIType.ptr], returns: FFIType.i32 },
    });
    // `monotonic_ns`: QPC in nanoseconds.
    const qpc = new BigInt64Array(1);
    kernel32.symbols.QueryPerformanceFrequency(ptr(qpc));
    const frequency = qpc[0]!;
    const now = () => {
      kernel32.symbols.QueryPerformanceCounter(ptr(qpc));
      const t = qpc[0]!;
      return Number((t / frequency) * 1_000_000_000n + ((t % frequency) * 1_000_000_000n) / frequency);
    };
    const watched = await open("surface-reshown", { SK_OCCLUSION: "1" });
    let cover = 0n;
    try {
      const ring: Producer = { name: "feedback", source: "bgra", ring: 3, on: watched };
      const hwnd = await watched.hwnd();
      await showForOcclusion(watched);
      // How long after `at` frames still dropped as hidden.
      const hiddenFor = (f: Feedback, at: number) => Math.max(0, ...f.hiddenAt.map((t) => (t - at) / 1e6));

      let restoredAt = 0;
      const restore = await feedback(
        60,
        300,
        false,
        async () => {
          await watched.eval("__sk_window_verb('minimize'); 'ok'");
          const by = Date.now() + 10_000;
          while (user32.symbols.IsIconic(hwnd) === 0 && Date.now() < by) await Bun.sleep(20);
          expect(user32.symbols.IsIconic(hwnd)).not.toBe(0);
          await Bun.sleep(1_000);
          restoredAt = now();
          user32.symbols.ShowWindow(hwnd, 4 /* SW_SHOWNOACTIVATE */);
          await Bun.sleep(600);
        },
        ring,
      );

      const rect = new Int32Array(4);
      user32.symbols.GetWindowRect(hwnd, ptr(rect));
      const [left, top, right, bottom] = rect;
      let uncoveredAt = 0;
      const uncover = await feedback(
        60,
        300,
        false,
        async () => {
          cover = BigInt(
            user32.symbols.CreateWindowExW(
              0x0800_0088,
              ptr(Buffer.from("STATIC\0", "utf16le")),
              null,
              0x8000_0000,
              left! - 8,
              top! - 8,
              right! - left! + 16,
              bottom! - top! + 16,
              0n,
              0n,
              0n,
              null,
            ),
          );
          expect(cover).not.toBe(0n);
          user32.symbols.ShowWindow(cover, 4 /* SW_SHOWNOACTIVATE */);
          await Bun.sleep(500);
          uncoveredAt = now();
          user32.symbols.DestroyWindow(cover);
          cover = 0n;
          await Bun.sleep(600);
        },
        ring,
      );
      console.log(
        `hidden after a restore for ${hiddenFor(restore, restoredAt).toFixed(1)} ms (${restore.hidden} hidden), ` +
          `after the cover went away for ${hiddenFor(uncover, uncoveredAt).toFixed(1)} ms (${uncover.hidden} hidden)`,
      );
      expect(restore.hidden).toBeGreaterThan(0);
      expect(uncover.hidden).toBeGreaterThan(0);
      expect(hiddenFor(restore, restoredAt)).toBeLessThan(100);
      expect(hiddenFor(uncover, uncoveredAt)).toBeLessThan(100);
    } finally {
      if (cover) user32.symbols.DestroyWindow(cover);
      user32.close();
      kernel32.close();
      await watched.close();
    }
  },
  T,
);

const privateBytes = (pid: number) =>
  Number(
    spawnSync("pwsh", ["-NoProfile", "-Command", `(Get-Process -Id ${pid}).PrivateMemorySize64`], {
      encoding: "utf8",
      windowsHide: true,
    }).stdout.trim(),
  );

test.skipIf(!WINDOWS)(
  "a removed renderer device is reported at once, refuses presents, and is replaced",
  async () => {
    const removed = await open("surface-device-removed");
    try {
      const shared: Producer = { name: "feedback", source: "shared", ring: 1, on: removed };
      await until(
        () => callOn(removed, "stats", "feedback") as Promise<Stats>,
        (s) => s.visible,
      );
      let at = 0;
      const bytes = [0, 0, 0];
      // As fast as it goes, so a frame is usually waiting for the window when the device goes.
      const f = await feedback(
        0,
        500,
        false,
        async () => {
          bytes[0] = privateBytes(removed.pid);
          at = Number(await callOn(removed, "removeDevice", "feedback"));
          await Bun.sleep(2_000);
          bytes[1] = privateBytes(removed.pid);
          await Bun.sleep(6_000);
          bytes[2] = privateBytes(removed.pid);
        },
        shared,
      );
      const [lost] = f.lostAt;
      const [recovered, generation] = f.readyAt[0] ?? [Infinity, 0];
      const taken = (from: number, to: number) => f.attempts.filter(([t, ok]) => ok && t >= from && t < to).length;
      console.log(
        `device lost ${lost === undefined ? "never" : `${((lost - at) / 1e6).toFixed(0)} ms`} after the removal, ` +
          `a new one ${((recovered - at) / 1e6).toFixed(0)} ms after it; ${f.deviceLost} frames dropped as deviceLost; ` +
          `${taken(lost ?? at, recovered)} presents taken in between, ${taken(recovered, Infinity)} after; ` +
          `private bytes ${bytes.map((b) => (b / 2 ** 20).toFixed(0)).join(" -> ")} MiB`,
      );
      expect(lost! - at).toBeLessThan(2e9);
      expect(f.exactlyOnce).toBe(true);
      // The new device is taken just before its DeviceReady is heard.
      expect(taken(lost!, recovered - 1e6)).toBe(0);
      expect(f.lostAt.length).toBe(1);
      expect(f.readyAt.length).toBe(1);
      expect(generation).toBeGreaterThan(1);
      expect(taken(recovered, Infinity)).toBeGreaterThan(0);
      expect(bytes[2]! - bytes[1]!).toBeLessThan(32 * 2 ** 20);
      const again = await feedback(60, 1_000, false, undefined, shared);
      expect(again.exactlyOnce).toBe(true);
      expect(again.presented).toBeGreaterThan(0);
    } finally {
      await removed.close();
    }
  },
  T,
);

test(
  "clearing withdraws the frame and tells the element",
  async () => {
    const before = (await stats("fill")).shown;
    await call("present", "fill", "bgra", [255, 0, 0, 255], 32, 32);
    await until(
      () => stats("fill"),
      (s) => s.shown > before,
    );
    await call("clear", "fill");
    if (SCREENSHOTS) {
      const b = await box("#fill");
      const px = await until(shoot, (p) => near(p(b.x + b.w - 10, b.y + b.h - 10), WHITE));
      expect(px(b.x + b.w - 10, b.y + b.h - 10)).toEqual(WHITE);
    }
    const events = () => app.eval("globalThis.surfaceEvents.join('|')") as Promise<string>;
    expect(await until(events, (e) => e.includes("fill:lost:cleared"))).toContain("fill:lost:cleared");
  },
  T,
);

test(
  "the element's dynamic-range-limit reaches SurfaceInfo, inherited or its own",
  async () => {
    const set = (id: string, value: string) =>
      app.eval(`document.getElementById("${id}").style.setProperty("dynamic-range-limit", "${value}"); 0`);
    const computed = () =>
      app.eval(`getComputedStyle(document.getElementById("contain")).getPropertyValue("dynamic-range-limit")`);
    const limit = (want: string) =>
      until(
        () => stats("contain"),
        (s) => s.dynamicRangeLimit === want,
      );
    expect((await limit("no-limit")).dynamicRangeLimit).toBe("no-limit");
    try {
      await set("root", "standard");
      expect(await computed()).toBe("standard");
      const standard = await limit("standard");
      expect(standard.dynamicRangeLimit).toBe("standard");
      expect(standard.contentHeadroom).toBe(1);

      const mix = "dynamic-range-limit-mix(standard 25%, constrained 75%)";
      await set("contain", "dynamic-range-limit-mix(constrained 75%, standard 25%)");
      expect(await computed()).toBe(mix);
      expect((await limit(mix)).dynamicRangeLimit).toBe(mix);
    } finally {
      await set("root", "");
      await set("contain", "");
    }
  },
  T,
);

test.skipIf(!WINDOWS && !MACOS)(
  "dynamic-range answers for the window's display and the limit caps the headroom a frame is shown with",
  async () => {
    const s = await until(
      () => stats("contain"),
      (s) => s.display.known,
    );
    const output = s.display.hdr ? s.display.headroom : 1;
    expect(s.display.outputHeadroom).toBeCloseTo(output, 3);
    const matches = (query: string) => app.eval(`matchMedia(${JSON.stringify(query)}).matches`) as Promise<boolean>;
    for (const feature of ["dynamic-range", "video-dynamic-range"]) {
      expect(
        await until(
          () => matches(`(${feature}: high)`),
          (m) => m === s.display.hdr,
        ),
      ).toBe(s.display.hdr);
      expect(await matches(`(${feature}: standard)`)).toBe(true);
    }

    const set = (value: string) =>
      app.eval(`document.getElementById("contain").style.setProperty("dynamic-range-limit", "${value}"); 0`);
    const headroom = (limit: string) =>
      until(
        () => stats("contain"),
        (s) => s.dynamicRangeLimit === limit,
      ).then((s) => s.contentHeadroom);
    try {
      expect(await headroom("no-limit")).toBeCloseTo(output, 3);
      await set("standard");
      expect(await headroom("standard")).toBe(1);
      await set("constrained");
      expect(await headroom("constrained")).toBeCloseTo(Math.min(2, output), 3);
    } finally {
      await set("");
    }
  },
  T,
);

test.skipIf(!WINDOWS && !MACOS)(
  "appWindow.hdrOutput puts a window with no half-float frame in HDR, and takes it back out",
  async () => {
    const asked = await open("surface-hdr-request");
    try {
      const display = () => (callOn(asked, "stats", "contain") as Promise<Stats>).then((s) => s.display);
      const known = await until(display, (d) => d.known);
      expect(known.known).toBe(true);
      expect(known.outputHdr).toBe(false);
      expect(await asked.eval("__SK_WINDOW__.appWindow.hdrOutput")).toBe(false);
      await asked.eval("__SK_WINDOW__.appWindow.hdrOutput = true; 0");
      expect(await asked.eval("__SK_WINDOW__.appWindow.hdrOutput")).toBe(true);
      const on = await until(display, (d) => d.outputHdr === wantsHdr(d));
      expect(on.outputHdr).toBe(wantsHdr(on));
      await asked.eval("__SK_WINDOW__.appWindow.hdrOutput = false; 0");
      expect((await until(display, (d) => !d.outputHdr, 8_000)).outputHdr).toBe(false);
    } finally {
      await asked.close();
    }
  },
  T,
);

test.skipIf(!WINDOWS && !MACOS)(
  "appWindow.hdrOutput switches a window in an app that never made a surface",
  async () => {
    // No host call here names a surface: making one would take the ordinary surface path.
    const bare = await launch({
      app: "packages/test/fixtures/clip/src/main.ts",
      exe: EXE,
      window: [480, 360],
      label: "surface-hdr-request-bare",
      env: { SK_LOG: "info" },
    });
    try {
      const switches = async () =>
        (await bare.logs(0)).entries.map((e) => /switched to (HDR|standard) output/.exec(e.text)?.[1]).filter(Boolean);
      await bare.eval("globalThis.hostCall = __SK_HOST__.call; 0");
      const main = await mainWindowId(bare);
      const display = await until(
        () => displayFor(bare, main),
        (d) => !!d?.known,
      );
      expect(display?.known).toBe(true);
      expect(await bare.eval("matchMedia('(dynamic-range: high)').matches")).toBe(display!.hdr);
      const can = wantsHdr(display);
      await bare.eval("__SK_WINDOW__.appWindow.hdrOutput = true; 0");
      const on = await until(switches, (s) => s.length > 0, can ? 5_000 : 1_500);
      expect(on).toEqual(can ? ["HDR"] : []);
      await bare.eval("__SK_WINDOW__.appWindow.hdrOutput = false; 0");
      expect(await until(switches, (s) => s.length > 1, can ? 8_000 : 500)).toEqual(can ? ["HDR", "standard"] : []);
    } finally {
      await bare.close();
    }
  },
  T,
);

test.skipIf(!WINDOWS && !MACOS)(
  "an embedder's request reaches a pop-out that has stopped drawing, and so does taking it back",
  async () => {
    const idle = await launch({
      app: "packages/test/fixtures/hdr-popout/src/main.ts",
      exe: EXE,
      window: [480, 360],
      label: "surface-hdr-request-popout",
      env: { SK_LOG: "info" },
    });
    try {
      const id = (await until(
        () => idle.eval("popoutId()") as Promise<number>,
        (n) => n > 0,
      )) as number;
      expect(id).toBeGreaterThan(0);
      const main = await mainWindowId(idle);
      const display = (of: number) => displayFor(idle, of);
      const known = await until(
        () => display(id),
        (d) => !!d?.known,
      );
      expect(known?.known).toBe(true);
      expect(known?.outputHdr).toBe(false);
      // Both windows have drawn their one frame; nothing in the app moves from here on.
      await Bun.sleep(1_500);
      await callOn(idle, "hdrOutputFor", id, true);
      // Read once, after the wait: asking in a loop would be the activity that draws the window.
      await Bun.sleep(3_000);
      const on = await display(id);
      expect(on?.outputHdr).toBe(wantsHdr(on));
      // The request named one window: the main one stays as it was.
      expect((await display(main))?.outputHdr).toBe(false);
      await Bun.sleep(1_500);
      await callOn(idle, "hdrOutputFor", id, false);
      await Bun.sleep(6_000);
      expect((await display(id))?.outputHdr).toBe(false);
    } finally {
      await idle.close();
    }
  },
  T,
);

test(
  "a native layer hears where its sk-layer element is, in the frame that paints it",
  async () => {
    const told: string[] = [];
    // On Windows the composition device is committed right after the present of the frame that
    // carried the change, and only then is the layer told `presented`.
    const heard = (line: string) =>
      until(
        async () => (told.push(...((await call("layerLog")) as string[])), told),
        (all) => all.includes(line) && (!WINDOWS || all.indexOf("presented", all.indexOf(line)) > 0),
      );
    const then = (line: string) => (WINDOWS ? [line, "presented"] : [line]);
    expect(await heard("place:300,140,120,80")).toContain("place:300,140,120,80");
    expect(told[0]).toStartWith("attach:");
    expect(told.filter((line) => line.startsWith("attach:")).length).toBe(1);
    expect(told.slice(1)).toEqual(then("place:300,140,120,80"));

    told.length = 0;
    await app.eval("moveLayer(320); 0");
    expect(await heard("place:320,140,120,80")).toEqual(then("place:320,140,120,80"));

    told.length = 0;
    await app.eval("moveLayer(320, 160); 0");
    expect(await heard("place:320,140,160,80")).toEqual(then("place:320,140,160,80"));

    told.length = 0;
    await app.eval("moveLayer(null); 0");
    expect(await heard("hide")).toEqual(then("hide"));

    told.length = 0;
    await app.eval("moveLayer(300); 0");
    expect(await heard("place:300,140,120,80")).toEqual(then("place:300,140,120,80"));
  },
  T,
);

describe("a surface's input", () => {
  let pads: SkApp;
  let s = 1;
  beforeAll(async () => {
    pads = await launch({
      app: "packages/test/fixtures/surface-input/src/main.ts",
      exe: EXE,
      window: [480, 300],
      ...(WINDOWS ? { scale: 1.5 } : {}),
      label: "surface-input",
      env: { SK_POINTER_LOCK: "fake" },
    });
    s = Number(await pads.eval("devicePixelRatio"));
  }, T);
  afterAll(() => pads.close());

  const mouse = (kind: string, x: number, y: number, button = 0) => pads.send("mouse", { x, y, kind, button });
  const at = (x: number, y: number) => `${Math.round(x * s)},${Math.round(y * s)}`;
  const active = () => pads.eval("active()");

  /** What the first registration and the page heard of `run`; the second registration heard the same, in its turn. */
  async function heard(run: () => Promise<unknown>): Promise<string[]> {
    await callOn(pads, "inputLog");
    await run();
    await Bun.sleep(250);
    const log = (await callOn(pads, "inputLog")) as string[];
    const native = log.filter((line) => !line.startsWith("page: "));
    for (let i = 0; i < native.length; i += 2) expect(native[i + 1]).toBe(native[i]!.replace("a: ", "b: "));
    return log.filter((line) => !line.startsWith("b: ")).map((line) => line.replace("a: ", ""));
  }
  const listening = async (name: string, run: () => Promise<void>) => {
    await callOn(pads, "inputWatch", name);
    try {
      await run();
    } finally {
      await callOn(pads, "inputUnwatch");
    }
  };

  test(
    "a press focuses the surface, and keys reach the embedder ahead of the page",
    () =>
      listening("pad", async () => {
        const press = await heard(async () => {
          await mouse("move", 30, 40);
          await mouse("down", 30, 40);
          await mouse("up", 30, 40);
        });
        expect(press).toEqual([
          `move ${at(10, 20)}`,
          `button down 0 ${at(10, 20)}`,
          "focus true Element",
          `button up 0 ${at(10, 20)}`,
        ]);
        expect(await active()).toBe("pad");
        expect(await pads.eval("document.getElementById('pad').matches(':focus-visible')")).toBe(false);

        const keys = await heard(async () => {
          await pads.press("a", { action: "down" });
          await pads.press("a", { action: "down", repeat: true });
          await pads.press("a", { action: "up" });
        });
        expect(keys).toEqual([
          "key down KeyA a",
          "page: keydown KeyA",
          "key down KeyA a repeat",
          "page: keydown KeyA",
          "key up KeyA a",
        ]);

        const wheel = await heard(() => pads.send("wheel", { x: 30, y: 40, dy: 60 }));
        expect(wheel).toEqual([`wheel ${at(0, 60)} Pixel`]);
      }),
    T,
  );

  test(
    "what is down comes up when focus leaves, and once only",
    () =>
      listening("pad", async () => {
        await pads.eval("document.getElementById('pad').focus(); 0");
        const left = await heard(async () => {
          await pads.press("w", { action: "down" });
          await mouse("move", 40, 40);
          await mouse("down", 40, 40, 2);
          await pads.eval("document.getElementById('field').focus(); 0");
          await mouse("up", 40, 40, 2);
          await pads.press("w", { action: "up" });
        });
        expect(left.filter((line) => !line.startsWith("page: ") && !line.startsWith("move "))).toEqual([
          "key down KeyW w",
          `button down 2 ${at(20, 20)}`,
          "key up KeyW w",
          `button up 2 ${at(20, 20)}`,
          "focus false Element",
        ]);
      }),
    T,
  );

  for (const [how, gone, back] of [
    ["removed", "showPad(false)", "showPad(true)"],
    ["display: none", "displayPad(false)", "displayPad(true)"],
  ] as const) {
    test(
      `an element that goes (${how}) lets go of what is down`,
      () =>
        listening("pad", async () => {
          await pads.eval("document.getElementById('pad').focus(); 0");
          const log = await heard(async () => {
            await pads.press("d", { action: "down" });
            await pads.eval(`${gone}; 0`);
          });
          expect(log).toEqual(["key down KeyD d", "page: keydown KeyD", "key up KeyD d", "focus false Element"]);
          await pads.press("d", { action: "up" });
          await pads.eval(`${back}; 0`);
          await until(
            async () => (await pads.query("#pad")).nodes[0]?.bounds?.w ?? 0,
            (w) => w > 0,
          );
        }),
      T,
    );
  }

  test(
    "nofocus leaves focus where a press on a plain box puts it",
    async () => {
      await mouse("move", 180, 150);
      await mouse("down", 180, 150);
      await mouse("up", 180, 150);
      expect(await active()).not.toBe("aside");
      await pads.eval("document.getElementById('aside').focus(); 0");
      expect(await active()).toBe("aside");
    },
    T,
  );

  test(
    "a press names the frame that was on screen, not the latest one presented",
    async () => {
      await callOn(pads, "pickStart", "pad");
      await Bun.sleep(700);
      const count = 40;
      for (let i = 0; i < count; i++) {
        await mouse("down", 30, 40);
        await mouse("up", 30, 40);
        await Bun.sleep(20 + (i % 7));
      }
      await Bun.sleep(400);
      const presses = (await callOn(pads, "pickStop")) as { named: number; shown: number; latest: number }[];
      expect(presses.length).toBe(count);
      const off = presses.map((p) => p.named - p.shown);
      const lead = presses.map((p) => p.latest - p.shown);
      const told = `named - shown: ${off.join(" ")}; latest - shown: ${lead.join(" ")}`;
      const total = (frames: number[]) => frames.reduce((sum, n) => sum + Math.abs(n), 0);
      expect(total(lead)).toBeGreaterThan(0);
      // Near a change a press may be given the neighbour, and a software GPU shows frames at an uneven pace.
      expect(total(off), told).toBeLessThan(total(lead) / 3);
    },
    T,
  );

  test(
    "positions are the content box's, scrolled and transformed",
    () =>
      listening("turned", async () => {
        // Scrolled by 50, the 100 x 60 box is centred on (330, 100) and shown turned a quarter and 1.5 times as large.
        await pads.eval("document.getElementById('scroller').scrollTop = 50; 0");
        await Bun.sleep(200);
        const centre = await heard(() => mouse("move", 330, 100));
        expect(centre).toEqual([`move ${at(40, 22)}`]);
        // 30 down on the screen is 20 along the box's own x axis; 15 to the right is 10 up its y axis.
        const moved = await heard(() => mouse("move", 345, 130));
        expect(moved).toEqual([`move ${at(60, 12)}`]);
      }),
    T,
  );

  // macOS CI: a locked pointer's moves never arrive.
  test.skipIf(MACOS)(
    "a locked pointer sends its motion, and a release lets go of the buttons first",
    () =>
      listening("pad", async () => {
        await pads.eval("lock(); 0");
        await mouse("move", 100, 60);
        const taken = await heard(async () => {
          await mouse("down", 100, 60);
          await mouse("up", 100, 60);
        });
        expect(taken.at(-1)).toBe("lock true");
        const motion = await heard(async () => {
          await mouse("move", 5, 60);
          await mouse("move", 35, 50);
          await mouse("down", 35, 50, 2);
        });
        expect(motion.slice(-2)).toEqual([`delta ${at(30, -10)}`, `button down 2 ${at(80, 40)}`]);
        const released = await heard(() => pads.press("Escape"));
        expect(released.filter((line) => line.startsWith("button") || line.startsWith("lock"))).toEqual([
          `button up 2 ${at(80, 40)}`,
          "lock false",
        ]);
        await mouse("up", 35, 50, 2);
      }),
    T,
  );
});
