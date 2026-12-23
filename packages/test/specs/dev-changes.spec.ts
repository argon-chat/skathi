// The host applies what `sk dev` publishes: two builds at once, and one while the app is idle or minimised.

import { afterAll, test } from "bun:test";
import { readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { defineModule } from "../../cli/esm";
import { registration } from "../../cli/test/registration";
import { expect, launch, WINDOWS } from "../src/index";

const FIXTURE = "packages/test/fixtures/dev-changes/src";
const idOf = (name: string) => `${FIXTURE}/${name}.ts`;

const app = await launch({ app: `${FIXTURE}/main.ts`, window: [420, 160], label: "dev-changes" });
afterAll(() => app.close());

const manifest = JSON.parse(readFileSync(join(app.slotDir, "manifest.json"), "utf8")) as {
  rev: number;
  vendorRev: number;
};
const { vendorRev } = manifest;
let rev = manifest.rev;
const history: { id: string; kind: string; rev: number }[] = [];

/** What build.ts does for an edit of one module, in its order. */
function publish(name: string, from: string, to: string) {
  rev++;
  const file = join(app.slotDir, "modules", `${idOf(name).split("/").join("__")}.js`);
  const [id, source] = registration(readFileSync(file, "utf8"));
  writeFileSync(file, defineModule(id, source.replace(from, to)));
  history.push({ id, kind: "reload", rev });
  const changes = join(app.slotDir, "changes.json");
  writeFileSync(`${changes}.tmp`, JSON.stringify({ rev, vendorRev, changed: history.slice(-1), history }));
  renameSync(`${changes}.tmp`, changes);
}

test("changes published faster than the host looks for them all apply once", async () => {
  await expect(app.locator("#log")).toHaveText("a1 b1");
  publish("a", "a1", "a2");
  publish("b", "b1", "b2");
  await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2");
  publish("b", "b2", "b3");
  await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2 b3");
}, 30_000);

// No frame is due before the change has long been applied: only the published build can wake the app.
// Elsewhere the frame clock never waits, and a window another one covers may get no frame to report.
const idle = async () => {
  while (WINDOWS) {
    const state = (await app.send("perf")).idle as { onDemand: boolean; waitMs: number | null } | null;
    if (state && (state.onDemand || (state.waitMs ?? 0) > 60_000)) return;
    await Bun.sleep(50);
  }
};

test("an idle app applies a change without being touched", async () => {
  await idle();
  publish("a", "a2", "a3");
  await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2 b3 a3", { timeout: 3_000 });
  await idle();
  publish("a", "a3", "a4");
  await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2 b3 a3 a4", { timeout: 3_000 });
}, 30_000);

test("a change published after the output was deleted applies", async () => {
  await idle();
  rmSync(join(app.slotDir, "changes.json"));
  // The host reads both files in one look, and complains about this one.
  writeFileSync(join(app.slotDir, "effects-changed.json"), "{}");
  while (!readFileSync(app.hostLog, "utf8").includes("names no effects directory")) await Bun.sleep(50);
  publish("b", "b3", "b4");
  await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2 b3 a3 a4 b4", { timeout: 3_000 });
}, 30_000);

test.if(WINDOWS)(
  "a minimised app applies a change too",
  async () => {
    await app.eval("__sk_window_verb('minimize'); 0");
    while (!(await app.eval("document.hidden"))) await Bun.sleep(50);
    publish("b", "b4", "b5");
    await expect(app.locator("#log")).toHaveText("a1 b1 a2 b2 b3 a3 a4 b4 b5", { timeout: 3_000 });
  },
  30_000,
);
