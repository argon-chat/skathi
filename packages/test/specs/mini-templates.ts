// SK_MINI_HOST=<prod exe with devtools> bun test ./packages/test/specs/mini-templates.ts
// SK_JSC_AOT_HOST adds a control run. SK_MINI_TEMPLATES=minimal,svelte selects a subset.
// SK_MINI_APPS=<dir> replays existing <dir>/<template>/Mini Test <Template>.exe instead of building.
import { expect, test } from "bun:test";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { create, parseTemplate, TEMPLATES, type Template } from "../../cli/cli/create";
import { hostInfo } from "../../cli/cli/host";
import type { SkApp } from "../src/app";
import { WORK_DIR } from "../src/dist";
import { skExpect } from "../src/expect";

// A replay may itself live under .sk-test-artifacts.
process.env.SK_TEST_ARTIFACTS_READY = "1";
const { ARTIFACTS_DIR, artifactPath } = await import("../src/artifacts");
const { launch, SkCommandError } = await import("../src/app");
mkdirSync(ARTIFACTS_DIR, { recursive: true });
mkdirSync(WORK_DIR, { recursive: true });

async function starter(app: SkApp) {
  await skExpect(app.locator(".hint")).toHaveText(/^Hello from assets\/hello\.txt, packaged with Mini Test /);
  const count = skExpect(app.locator(".count"));
  await count.toHaveText("0 clicks");
  await app.locator(".button").first().click();
  await count.toHaveText("1 click");
  await app.locator(".button").first().click();
  await count.toHaveText("2 clicks");
  await app.locator(".ghost").click();
  await count.toHaveText("0 clicks");
}

async function waitForSurface(app: SkApp, selector: string, timeout: number) {
  const ready = app.locator(selector);
  const error = app.locator('[role="alert"] .unsupported-body').first();
  const deadline = Date.now() + timeout;
  let cursor = 0;
  while (Date.now() < deadline) {
    const { entries, next, dropped } = await app.logs(cursor);
    cursor = next;
    const failure = entries.find(
      (e) => e.kind === "error" || /\[js dispatch\]|unhandled rejection|uncaught/i.test(e.text),
    );
    if (failure) throw Error(failure.text);
    if (dropped) throw Error(`Lost ${dropped} host log entries while waiting for ${selector}`);
    if (await error.count()) throw Error(await error.textContent());
    if (await ready.count()) return;
    await Bun.sleep(200);
  }
  throw Error(`Timed out waiting for ${selector}`);
}

const exercise: Record<Template, (app: SkApp) => Promise<void>> = {
  minimal: starter,
  svelte: starter,
  async showcase(app) {
    const counter = app.locator(".hero .btn.primary");
    await skExpect(counter).toHaveText("Count up · 0");
    await counter.click();
    await skExpect(counter).toHaveText("Count up · 1");
    await app.locator('nav a[href="/window"]').click();
    await app.locator('nav a[href="/window"].router-link-exact-active').waitFor();
    await skExpect(app.locator(".page .head .title")).toHaveText("Window");
    // The view transition intercepts pointer events after the route has changed.
    const home = app.locator('nav a[href="/"]');
    const deadline = Date.now() + 3000;
    for (;;) {
      try {
        await home.click();
        break;
      } catch (error) {
        if (
          !(error instanceof SkCommandError && error.hostError.includes("cannot receive pointer events")) ||
          Date.now() >= deadline
        )
          throw error;
        await Bun.sleep(50);
      }
    }
    await app.locator('nav a[href="/"].router-link-exact-active').waitFor();
    await skExpect(counter).toHaveText("Count up · 1");
  },
  async player(app) {
    await skExpect(app.locator(".row")).toHaveCount(6);
    await skExpect(app.locator(".row.current .name")).toHaveText("Neon Petals!!");
    await app.locator('.volume .tool[title="Mute"]').click();
    await app.locator('.volume .tool[title="Unmute"]').click();
    await app.locator('.volume .tool[title="Mute"]').waitFor();
    const shuffle = app.locator('.buttons .tool[title="Shuffle"]');
    await shuffle.click();
    await skExpect(shuffle).toHaveClass("on");
    await shuffle.click();
    await skExpect(app.locator('.buttons .tool[title="Shuffle"].on')).toHaveCount(0);
    await app.locator('.like[title="Like"]').click();
    await app.locator(".row.current .heart").waitFor();
    await app.locator('.like.liked[title="Unlike"]').click();
    await skExpect(app.locator(".row.current .heart")).toHaveCount(0);
    await app.locator('.like[title="Like"]').waitFor();
  },
  async weather(app) {
    await skExpect(app.locator(".temp-row .temp")).toHaveText(/°$/, { timeout: 30_000 });
    await app.locator(".round.picker").click();
    await app.locator(".picker .chip.snow").click();
    await skExpect(app.locator(".condition")).toHaveText("Snow");
    await app.locator(".picker .chip.storm").click();
    await skExpect(app.locator(".condition")).toHaveText("Thunderstorm");
  },
  async draw(app) {
    await waitForSurface(app, '#draw[data-ready="true"]', 60_000);
    await app.locator("#menu").click();
    await app.locator("#new-drawing").click();
    await app.locator('#draw[data-layers="1"][data-strokes="0"]').waitFor();
    await app.locator("#menu").click();
    await app.locator("#load-sample").click();
    await app.locator('#draw[data-layers="3"][data-strokes="633"]').waitFor();
  },
  async chip8(app) {
    await skExpect(app.locator(".readout b")).toHaveText("AOT");
    await skExpect(app.locator(".note").first()).toHaveText(/^Bounce · [1-9]\d* bytes · CRC-32 /);
    await skExpect(app.locator(".status")).toHaveText("Running");
    await app.locator(".control.primary").click();
    await skExpect(app.locator(".status")).toHaveText("Paused");
    await app.locator(".program").nth(1).click();
    await skExpect(app.locator(".note").first()).toHaveText(/^Catch · [1-9]\d* bytes · CRC-32 /);
    await skExpect(app.locator(".status")).toHaveText("Running");
  },
  async sequencer(app) {
    await skExpect(app.locator(".row")).toHaveCount(6);
    await skExpect(app.locator(".step")).toHaveCount(96);
    const snare = ".row:nth-child(2) .step";
    const hits = skExpect(app.locator(snare + ".on"));
    await hits.toHaveCount(2);
    await app.locator(snare).nth(1).click();
    await hits.toHaveCount(3);
    await app.locator(snare).nth(1).click();
    await hits.toHaveCount(2);
  },
  async rv32(app) {
    await skExpect(app.locator(".readout b")).toHaveText("AOT");
    await skExpect(app.locator(".status")).toHaveText("Running");
    const frames = app.locator(".counter.frames");
    await skExpect(frames).toHaveText(/[1-9]/, { timeout: 90_000 });
    const count = async () => Number((await frames.textContent()).replace(/\D/g, ""));
    const first = await count();
    const { until } = await import("./_edited-app");
    await until("RV32 to draw the next frame", async () => (await count()) > first);
    await app.locator(".bar .control").first().click();
    await skExpect(app.locator(".status")).toHaveText(/^Paused at/);
    await skExpect(app.locator(".registers .register")).toHaveCount(32);
    const glass = app.locator(".bar .control").nth(4);
    await app.locator(".tube.glass").waitFor();
    await glass.click();
    await skExpect(app.locator(".tube.glass")).toHaveCount(0);
    await glass.click();
    await app.locator(".tube.glass").waitFor();
  },
  async git(app) {
    await skExpect(app.locator(".welcome h1")).toHaveText("Open a repository");
    await app.locator("#open-button").click();
    const dialog = await app.waitForDialog().catch(async (error: unknown) => {
      const notice = app.locator(".notice.error").first();
      if (await notice.isVisible()) throw Error(await notice.textContent());
      throw error;
    });
    expect(dialog.kind).toBe("folder");
    expect((await app.cancelDialog(dialog.id)).cancelled).toBe(true);
    await skExpect(app.locator(".notice.error")).toHaveCount(0);
  },
  async fluidsim(app) {
    await waitForSurface(app, '#fluidsim[data-ready="true"][data-scene="water"]', 300_000);
    const fps = skExpect(app.locator(".perf b").first());
    await fps.toHaveText(/^[1-9]\d*$/, { timeout: 30_000 });
    await skExpect(app.locator(".perf b").nth(3)).toHaveText(/^[1-9]/, { timeout: 30_000 });
    const pause = app.locator('#play[aria-label="Pause"]');
    const resume = app.locator('#play[aria-label="Play"]');
    await pause.click();
    await resume.waitFor();
    await resume.click();
    await pause.waitFor();
    await fps.toHaveText(/^[1-9]\d*$/);
    await pause.click();
    await resume.waitFor();
    await skExpect(app.locator('[role="alert"]')).toHaveCount(0);
  },
};

const { SK_MINI_HOST, SK_JSC_AOT_HOST, SK_MINI_APPS, SK_MINI_TEMPLATES } = process.env;
if (process.platform !== "win32" || process.arch !== "x64") throw Error("Mini templates require Windows x64.");
if (!!SK_MINI_HOST === !!SK_MINI_APPS) throw Error("Set either SK_MINI_HOST or SK_MINI_APPS.");
const selected = SK_MINI_TEMPLATES === undefined ? TEMPLATES : SK_MINI_TEMPLATES.split(",").map(parseTemplate);

function workload(path: string, mini: boolean) {
  const host = resolve(path);
  const info = hostInfo(host);
  if (info.mode !== "prod" || !info.devtools || !info.aot || info.features.includes("no-jsc") !== mini)
    throw Error(`Expected a ${mini ? "mini" : "JSC"} AOT prod host with devtools at ${host}.`);
  console.log(`${info.variant} host (${info.profile}), release bundle`);
  return { host, variant: info.variant };
}

const mini = SK_MINI_HOST ? workload(SK_MINI_HOST, true) : null;
const jsc = SK_JSC_AOT_HOST ? workload(SK_JSC_AOT_HOST, false) : null;
type Engine = "mini" | "jsc";

async function executable(template: Template, engine: Engine, name: string, work: string) {
  if (engine === "mini" && SK_MINI_APPS) {
    const title = template.charAt(0).toUpperCase() + template.slice(1);
    const exe = resolve(SK_MINI_APPS, template, `Mini Test ${title}.exe`);
    if (!existsSync(exe)) throw Error(`Missing template executable at ${exe}. Check SK_MINI_APPS.`);
    return exe;
  }
  const target = join(work, "source");
  create(target, { name, template, platforms: ["windows"], agents: "none", keepDevtools: true });
  if (template === "rv32") {
    const cached = join(WORK_DIR, "doom1.wad");
    const wad = join(target, "assets", "doom1.wad");
    if (existsSync(cached)) copyFileSync(cached, wad);
    const install = Bun.spawnSync(["bun", "scripts/fetch-wad.mjs"], { cwd: target, windowsHide: true });
    if (!install.success || !existsSync(wad))
      throw Error(`RV32 needs game data. Put doom1.wad at ${cached}.\n${install.stderr.toString()}`);
    if (!existsSync(cached)) copyFileSync(wad, cached);
  }
  const { buildApp } = await import("../../cli/cli/build-app");
  const built = await buildApp({
    target,
    out: join(work, "out"),
    mode: "release",
    aot: true,
    ...(engine === "mini" ? { mini: true, host: mini!.host } : jsc!),
  });
  expect(built.variant).toBe(engine === "mini" ? "mini" : jsc!.variant);
  if (!built.exe || !built.native) throw Error(`Missing AOT image for ${name}.`);
  if (engine === "mini") expect(built.native.container).toBeNull();
  return built.exe;
}

async function verify(template: Template, engine: Engine, work: string) {
  const name = "mini-test-" + template;
  const exe = await executable(template, engine, name, work);
  const app = await launch({
    app: name,
    packaged: name,
    exe,
    label: `${engine}-${template}`,
    launchTimeout: 45_000,
    env: {
      SK_APP_ENGINE: "auto",
      SK_PERF: "1",
      SK_DATA_DIR: join(work, "profile"),
      SK_DEVTOOLS_SETTINGS: join(work, "settings.json"),
      SK_DIALOGS: "scripted",
      SK_WINDOW_FOCUS: "never",
      SK_SINGLE_INSTANCE: "0",
    },
  });
  try {
    const ping: unknown = await app.send("ping");
    if (!ping || typeof ping !== "object" || !("features" in ping) || !Array.isArray(ping.features))
      throw Error("The host did not report its devtools features.");
    expect(ping.features.includes("mini-aot")).toBe(engine === "mini");
    await app.expectNoErrors();
    await exercise[template](app);
    await app.expectNoErrors();
    const { entries, dropped } = await app.logs();
    expect(dropped ?? 0).toBe(0);
    expect(entries.filter((e) => /\[js dispatch\]|unhandled rejection|uncaught/i.test(e.text))).toEqual([]);
    if (engine === "jsc") {
      expect(readFileSync(app.hostLog, "utf8")).toContain("[native-aot] selected application image");
      expect(await app.eval("typeof globalThis.__SK_AOT_HOST__")).toBe("object");
    }
  } catch (error) {
    console.error(`Host log: ${app.hostLog}\n${await app.tailLogs()}`);
    throw error;
  } finally {
    await app.close();
  }
}

async function removeWork(work: string) {
  // Windows can keep the profile and executable open briefly after the host is killed.
  const end = Date.now() + 10_000;
  for (;;) {
    try {
      rmSync(work, { recursive: true, force: true });
      return;
    } catch (error) {
      if (
        Date.now() >= end ||
        !(error instanceof Error && "code" in error && ["EBUSY", "EPERM", "ENOTEMPTY"].includes(String(error.code)))
      )
        throw error;
      await Bun.sleep(100);
    }
  }
}

for (const template of new Set(selected)) {
  for (const engine of jsc ? (["jsc", "mini"] as const) : (["mini"] as const)) {
    const mode = engine === "mini" && SK_MINI_APPS ? "prebuilt" : "release";
    test(
      `${engine} AOT · ${mode} · ${template}`,
      async () => {
        const work = mkdtempSync(join(WORK_DIR, "template-"));
        try {
          await verify(template, engine, work);
        } catch (error) {
          const crash = join(work, "profile", "crashes", "crash-1.txt");
          if (existsSync(crash)) {
            const path = artifactPath(`${engine}-${template}-crash`, "txt");
            copyFileSync(crash, path);
            console.error(`Crash report: ${path}`);
          }
          throw error;
        } finally {
          await removeWork(work);
        }
      },
      template === "fluidsim" ? 600_000 : 240_000,
    );
  }
}
