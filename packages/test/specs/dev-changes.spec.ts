// `sk dev` can publish two builds before the host looks: the app applies the changes of both, each once.

import { afterAll, test } from "bun:test";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { defineModule } from "../../cli/esm";
import { registration } from "../../cli/test/registration";
import { expect, launch } from "../src/index";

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
