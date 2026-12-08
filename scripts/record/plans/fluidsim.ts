// The landing page's fluidsim clip: the water scene running, stirred and then poured into with the
// app's own tools. Recorded with ray tracing on: under the release host, the shadow cascades' far ground
// flickers between shadowed and lit while the pointer moves.
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { resolveCompiler } from "../../../packages/cli/effects/redslangc";
import { REPO, TARGET, WORK_DIR, type SkApp } from "../../../packages/test/src/index";
import type { Driver, Pt } from "../driver";
import { DEMO_HANDLE } from "../handle";
import type { AppPlans, Prepared } from "../record";
import { sleep } from "../win32";

const TEMPLATE = join(REPO, "templates", "fluidsim");
const json = (v: unknown) => JSON.stringify(v, null, 2) + "\n";

/**
 * The template laid out as an app. It keeps the name `fluidsim`, so its bakes come from the cache a run
 * of the template already filled (%LOCALAPPDATA%\fluidsim) instead of being baked again.
 */
async function prepare(): Promise<Prepared> {
  mkdirSync(WORK_DIR, { recursive: true });
  const dir = mkdtempSync(join(WORK_DIR, "record-fluidsim-"));
  for (const d of ["src", "shaders"]) cpSync(join(TEMPLATE, d), join(dir, d), { recursive: true });
  cpSync(join(REPO, "packages", "cli", "templates", "icon.png"), join(dir, "icon.png"));
  writeFileSync(
    join(dir, "sk.config.json"),
    json({
      name: "fluidsim",
      productName: "Fluidsim",
      version: "0.1.0",
      window: {
        title: "Fluidsim",
        backdrop: "none",
        width: 1280,
        height: 820,
        titleBarStyle: "hidden",
        titleBarHeight: 40,
      },
      windows: { exeName: "Fluidsim", icon: "icon.png", shaderModel: "6.5" },
    }),
  );
  const release = join(REPO, "target", TARGET, "release", "sk-app.exe");
  if (existsSync(release)) process.env.SK_TEST_HOST ??= release;
  const dxc = join(dirname((await resolveCompiler()).path), "dxcompiler.dll");
  return {
    app: relative(REPO, join(dir, "src/main.ts")).replaceAll("\\", "/"),
    env: { SK_APP_NAME: "fluidsim", SK_DXCOMPILER: dxc },
    dispose: () => rmSync(dir, { recursive: true, force: true }),
  };
}

/** Waits for the water scene to be loaded and running, with the settings panel put away. */
async function ready(app: SkApp): Promise<void> {
  for (let i = 0; i < 600; i++) {
    const state = String(
      await app.eval(
        `typeof fluidsim === "object" && document.querySelector("main")?.dataset.ready === "true" && !document.querySelector(".hint.shown")`,
      ),
    );
    if (state === "true") {
      await app.eval(
        `document.querySelector("aside.panel") && window.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab" })); "ok"`,
      );
      return;
    }
    await sleep(100);
  }
  throw new Error("the water scene did not load; see the host log");
}

/** Circles `centre` with the button held, `turns` times in `ms`. */
async function circle(d: Driver, centre: Pt, r: Pt, turns: number, ms: number) {
  const start = Date.now();
  for (;;) {
    const t = Math.min(1, (Date.now() - start) / ms);
    const a = t * turns * 2 * Math.PI;
    await d.jump({ x: Math.round(centre.x + r.x * Math.sin(a)), y: Math.round(centre.y - r.y * Math.cos(a)) });
    if (t >= 1) return;
    await sleep(14);
  }
}

/** Sweeps from `a` to `b` and back with the button held. */
async function sweep(d: Driver, a: Pt, b: Pt, ms: number) {
  const start = Date.now();
  for (;;) {
    const t = Math.min(1, (Date.now() - start) / ms);
    const s = (1 - Math.cos(t * 2 * Math.PI)) / 2;
    await d.jump({ x: Math.round(a.x + (b.x - a.x) * s), y: Math.round(a.y + (b.y - a.y) * s) });
    if (t >= 1) return;
    await sleep(14);
  }
}

const tool = (label: string) => `nav.rail button[aria-label="${label}"]`;
/** Above the sunlit side of the pool and the surf line. */
const CAMERA = { target: [2.4, 0.3, 0.4], yaw: -0.9, pitch: 0.62, distance: 6.5 };
/** Gentler than the defaults, so the spray does not hide the pool this close. */
const TOOLS = { toolRadius: 0.25, toolStrength: 0.6, pourRate: 3000 };
const REST = { x: 1000, y: 330 };
const STIR = { x: 470, y: 520 };
const POUR = { x: 300, y: 360 };

export const plans: AppPlans = {
  app: "fluidsim",
  group: "",
  window: [1280, 820],
  backdrop: "opaque",
  prepare,
  clips: {
    fluidsim: {
      poster: 0.97,
      settle: 4000,
      async show(app) {
        await ready(app);
        await app.eval(
          `fluidsim.renderer.camera.set(${JSON.stringify(CAMERA)});
          Object.assign(fluidsim.controls, ${JSON.stringify(TOOLS)});
          fluidsim.view.rayTracing.enabled = true;
          "ok"`,
        );
        await app.eval(`(() => {\n${DEMO_HANDLE}\n  return "ok";\n})()`);
      },
      async plan(d) {
        const start = Date.now();
        await sleep(500);
        await d.show(REST);
        await d.click(await d.center(tool("Stir")));
        await d.move(STIR, 800);
        await d.down();
        await circle(d, STIR, { x: 110, y: 60 }, 2, 4000);
        await d.up();
        await d.click(await d.center(tool("Pour")));
        await d.move(POUR, 800);
        await d.down();
        await sweep(d, POUR, { x: 560, y: 300 }, 3000);
        await d.up();
        await d.click(await d.center(tool("Orbit")));
        await d.move(REST, 700);
        await d.hide();
        await sleep(900);
        return { start, end: Date.now() };
      },
    },
  },
};
