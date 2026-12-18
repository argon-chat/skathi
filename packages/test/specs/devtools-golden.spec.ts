import { expect as check, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { commandNames } from "../../cli/devtools/commands";
import { expect, launch, type SkApp, WINDOWS, WORK_DIR } from "../src/index";

const golden = join(import.meta.dir, "../golden/devtools");
const output = join(WORK_DIR, "golden/devtools");

function shape(value: unknown): unknown {
  if (value === null) return "null";
  if (Array.isArray(value)) {
    const variants = new Map<string, unknown>();
    for (const item of value) {
      const variant = shape(item);
      variants.set(JSON.stringify(variant), variant);
    }
    return [...variants.keys()].sort().map((key) => variants.get(key));
  }
  if (typeof value !== "object") return typeof value;
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record).sort();
  return Object.fromEntries(keys.map((key) => [key, shape(record[key])]));
}

function compare(replies: Map<string, unknown>, failures: string[]) {
  const changed: string[] = [];
  const update = process.env.SK_UPDATE_GOLDEN === "1";
  const files = existsSync(golden) ? readdirSync(golden).filter((f) => f.endsWith(".json")) : [];
  for (const [name, reply] of replies) {
    const path = join(golden, `${name}.json`);
    if (!existsSync(path) || !isDeepStrictEqual(JSON.parse(readFileSync(path, "utf8")), reply)) changed.push(name);
  }
  const stale = files.filter((f) => !replies.has(f.slice(0, -5)));
  if (!update && !changed.length && !stale.length && !failures.length) return;
  mkdirSync(output, { recursive: true });
  for (const [name, reply] of replies) {
    writeFileSync(join(output, `${name}.json`), JSON.stringify(reply, null, 2) + "\n");
  }
  if (failures.length) throw new Error(`Incomplete DevTools capture in ${output}\n${failures.join("\n")}`);
  throw new Error(
    `DevTools goldens requested or changed [${changed.join(", ")}]. Obsolete [${stale.join(", ")}]. ` +
      `Review ${output}, replace packages/test/golden/devtools/*.json and commit the reviewed files.`,
  );
}

async function capture(app: SkApp, dir: string, replies: Map<string, unknown>) {
  const commands = new Set<string>();
  const failures: string[] = [];
  async function record(cmd: string, args: Record<string, unknown> = {}, variant = String(args.op ?? "")) {
    const name = variant ? `${cmd}.${variant}` : cmd;
    const reply = await app.wire.request(cmd, args);
    commands.add(cmd);
    if (!reply.ok) {
      failures.push(`${name} failed with ${reply.error}`);
      return;
    }
    if (replies.has(name)) throw new Error(`Duplicate golden ${name}`);
    replies.set(name, shape(reply));
  }

  const tile = { selector: ".tile" };
  const field = { selector: "#field" };
  const scroll = { selector: ".scroll", dy: 12 };
  await expect(app.locator(".tile")).toHaveText("ready");
  await expect(app.locator(".tile")).toBeVisible();
  const node = (await app.locator(".tile").resolve()).node.id;
  await record("ping");
  await record("windows");
  await record("windows", { native: true }, "native");
  await record("query", tile);
  await record("query", { ...tile, ids: true }, "ids");
  await record("text", tile);
  await record("tree");
  await record("styles", tile);
  await record("rules", tile);
  await record("highlight", tile);
  await record("highlight", { clear: true }, "clear");
  await record("screenshot", { path: join(dir, "scene.png"), backend: "render_to_image" });
  await record("effects");
  await record("effects", { op: "painted" });
  await record("effects", { op: "node", node });
  await record("effects", { op: "set", node, value: "frost(0.7, 12px)" });
  await record("effects", { op: "reset", node });
  await record("eval", { js: 'console.log("%cfixture", "color:red"); 42' });
  await record("eval", { js: 'throw new Error("fixture")' }, "exception");
  await record("logs");
  await record("mem");
  await record("mem", { gc: true, code: true, regions: true }, "detailed");
  // Keep the idle clock's nullable deadlines deterministic while sampling perf.
  await app.eval(`globalThis.timer = setTimeout(() => {}, 60000);
    requestAnimationFrame(function tick() { globalThis.frame = requestAnimationFrame(tick) }); 0`);
  await app.send("ping");
  await record("perf");
  await app.eval("cancelAnimationFrame(globalThis.frame); clearTimeout(globalThis.timer); 0");
  await record("isolates");
  await record("permissions");
  await record("power");
  await record("power", { scheme: "balanced", pressure: "nominal" }, "override");
  await record("media", { feature: "orientation", value: "portrait" });
  await record("raise");
  await record("storage", { op: "set", key: "key", value: "value" });
  await record("storage", { op: "list" });
  await record("storage", { op: "remove", key: "key" });
  await record("storage", { op: "clear" });
  await record("indexeddb", { op: "list" });
  await record("indexeddb", { op: "schema", database: "fixture" });
  await record("indexeddb", { op: "records", database: "fixture", store: "notes" });

  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response("reply") });
  try {
    const url = `http://127.0.0.1:${server.port}/fixture`;
    await app.eval(`fetch("${url}", { method: "POST", body: "request" }).then(r => r.text()); 0`);
    const deadline = Date.now() + 10_000;
    for (;;) {
      const net: { entries: { seq: number; url: string }[] } = await app.send("net");
      const entry = net.entries.find((row) => row.url === url);
      if (entry) {
        const detail: { timing?: { bodyMs?: number } } = await app.send("net_detail", { seq: entry.seq });
        if (detail.timing?.bodyMs !== undefined) {
          await record("net");
          await record("net_detail", { seq: entry.seq });
          await record("net-detail", { seq: entry.seq });
          break;
        }
      }
      if (Date.now() >= deadline) throw new Error("The fixture fetch did not finish recording its body");
      await Bun.sleep(50);
    }
  } finally {
    server.stop(true);
  }
  await record("net_cache");
  await record("net-cache");
  await record("net_cache", { op: "clear" });

  await record("mouse", { ...tile, kind: "move" });
  await record("pick");
  await record("pick", { op: "status" });
  await record("mouse_pressure", { ...tile, stage: 1, pressure: 0.5 });
  await record("mouse", { kind: "release" }, "release");
  await record("click", tile);
  await record("pen", { ...tile, kind: "hover" });
  await record("touch", { ...tile, kind: "start" });
  await app.send("touch", { ...tile, kind: "end" });
  await record("pinch", { ...tile, scale: 1.1 });
  await record("wheel", scroll);
  await record("scroll", scroll);
  await record("drag-files", { ...tile, paths: [join(dir, "scene.png")] });
  await record("focus", field);
  await record("type", { ...field, text: "test" });
  await record("ime", { ...field, text: "X", commit: true });
  await record("key", { ...field, key: "End" });
  await record("key", { key: "Home" }, "focused");
  await app.locator("#file").click({ real: true });
  const dialog = await app.waitForDialog();
  await record("dialog", { op: "list" });
  await record("dialog", { op: "cancel", id: dialog.id });
  await app.locator("#file").click({ real: true });
  const file = await app.waitForDialog();
  await record("dialog", { op: "answer", id: file.id, paths: [join(dir, "scene.png")] });
  await app.eval(`globalThis.denied = false;
    navigator.mediaDevices.getUserMedia({ audio: true }).catch(() => { globalThis.denied = true }); 0`);
  const question = await app.waitForQuestion();
  await record("dialog", { op: "list" }, "question");
  await record("dialog", { op: "choose", id: question.id, button: 1 });
  const deadline = Date.now() + 5000;
  while (!(await app.eval("globalThis.denied"))) {
    if (Date.now() > deadline) throw new Error("The scripted microphone denial did not settle");
    await Bun.sleep(25);
  }
  await record("permissions", { op: "list" }, "decided");
  await record("permissions", { op: "reset", name: "microphone" });

  await record("allocations", { op: "status" });
  await app.send("allocations", { op: "start", maxEvents: 4096 });
  await record("capture-heartbeat");
  await app.send("tree");
  await record("allocations", { op: "snapshot" });
  await record("allocations", { op: "stop" });
  await record("trace", { op: "start" });
  await record("trace", { op: "mark", label: "fixture" });
  await app.query(".tile");
  await record("trace", { op: "peek" });
  await record("trace", { op: "stop" });
  await record("trace", { op: "recording-start" });
  await app.send("tree");
  await record("trace", { op: "recording-status" });
  await record("trace", { op: "recording-stop" });
  const pageArgs = { op: "frames", offset: 1, limit: 1 };
  await record("trace", pageArgs);
  const page: { frames: { id: number }[] } = await app.send("trace", pageArgs);
  await record("trace", { op: "frame", frameId: page.frames[0]!.id, limit: 1 });

  await app.eval(`{
    const tile = document.querySelector(".tile");
    tile.setAttribute("draggable", "true");
    tile.addEventListener("dragstart", e => {
      e.dataTransfer.setData("text/plain", "fixture");
      tile.dataset.dragging = "yes";
    });
  }`);
  await record("drag-document", { kind: "arm" }, "arm");
  const distance = Number(await app.eval("__sk_drag_threshold()[0]")) + 1;
  const down: { x: number; y: number } = await app.send("mouse", { ...tile, kind: "down" });
  await app.send("mouse", { kind: "move", x: down.x + distance, y: down.y, held: true });
  await app.locator('.tile[data-dragging="yes"]').waitFor();
  await app.send("drag-document", { kind: "enter", ...field });
  await record("drag-document", { kind: "drop", ...field });

  check(commandNames().filter((cmd) => !commands.has(cmd))).toEqual([]);
  return failures;
}

// Windows has both the full memory report and scene screenshots on the desktop CI runner.
test.skipIf(!WINDOWS)(
  "DevTools wire replies match the protocol goldens",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-devtools-golden-"));
    const replies = new Map<string, unknown>();
    let app: SkApp | undefined;
    try {
      app = await launch({
        app: "packages/test/fixtures/devtools-protocol/src/main.ts",
        label: "devtools-golden",
        env: { SK_DATA_DIR: dir, SK_DIALOGS: "scripted", SK_WINDOW_FOCUS: "never", SK_MEDIA_CAPTURE: "fake" },
      });
      const failures = await capture(app, dir, replies).catch((error: unknown) => [
        error instanceof Error ? (error.stack ?? error.message) : String(error),
      ]);
      compare(replies, failures);
    } finally {
      await app?.close();
      // The closed host can hold its data dir briefly on Windows; a leftover temp dir must not hide the comparison.
      try {
        rmSync(dir, { recursive: true, force: true, maxRetries: 30 });
      } catch {}
    }
  },
  120_000,
);
