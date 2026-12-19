import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, testHost, WINDOWS } from "../src/index";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/power/src/main.ts",
  label: "power",
});
afterAll(() => app.close());

const states = ["nominal", "fair", "serious", "critical"];
const schemes = ["balanced", "saving", "performance"];

async function awaitValue<T>(read: () => Promise<T>, done: (value: T) => boolean): Promise<T> {
  const deadline = Date.now() + 8000;
  let value = await read();
  while (!done(value) && Date.now() < deadline) {
    await Bun.sleep(50);
    value = await read();
  }
  return value;
}

const js = async <T>(expression: string): Promise<T> => JSON.parse(await app.eval(`JSON.stringify(${expression})`));

async function swayInhibited(): Promise<boolean | undefined> {
  const tree = Bun.spawnSync(["swaymsg", "-r", "-t", "get_tree"], {
    windowsHide: true,
    stdin: "ignore",
    stdout: "pipe",
    stderr: "pipe",
  });
  if (!tree.success) throw new Error(tree.stderr.toString());
  function visit(node: unknown): boolean | undefined {
    if (!node || typeof node !== "object") return;
    if ("pid" in node && node.pid === app.pid && "inhibit_idle" in node && typeof node.inhibit_idle === "boolean") {
      return node.inhibit_idle;
    }
    const branches = ["nodes" in node && node.nodes, "floating_nodes" in node && node.floating_nodes];
    for (const children of branches) {
      if (!Array.isArray(children)) continue;
      for (const child of children) {
        const inhibited = visit(child);
        if (inhibited !== undefined) return inhibited;
      }
    }
    return undefined;
  }
  return visit(JSON.parse(tree.stdout.toString()));
}

test("power lists the page's awake hold until reload", async () => {
  const sway = process.env.SK_TEST_SWAY === "1";
  if (sway) expect(await awaitValue(swayInhibited, (value) => value === false)).toBe(false);
  const holds = async () =>
    (
      (await app.send("power")) as {
        holds: { level: string; reason: string; owner: string; heldMs: number; backend: string }[];
      }
    ).holds;
  const acquire = async () => {
    await app.eval(`globalThis.awakeResult = "";
    __sk_std.power.power.keepAwake({level:"display",reason:"Offline export"}).then(
      h => { globalThis.pageHold = h; awakeResult = "held"; }, e => awakeResult = e.name);
    "requested"`);
    return awaitValue(() => js<string>("awakeResult"), Boolean);
  };
  const host = await testHost();
  if (host.edition !== "desktop" && !host.stdModules.has("power")) {
    expect(await acquire()).toBe("NotSupportedError");
    expect(await holds()).toEqual([]);
    return;
  }
  expect(await acquire()).toBe("held");
  const active = await holds();
  expect(active).toHaveLength(1);
  expect(active[0]).toMatchObject({ level: "display", reason: "Offline export", owner: "page" });
  expect(active[0]?.heldMs).toBeGreaterThanOrEqual(0);
  expect(active[0]?.backend.length).toBeGreaterThan(0);
  if (sway) {
    expect(active[0]?.backend).toBe("wayland");
    expect(await awaitValue(swayInhibited, Boolean)).toBe(true);
    await app.eval("pageHold.release(); 'released'");
    expect(await awaitValue(swayInhibited, (value) => value === false)).toBe(false);
    expect(await acquire()).toBe("held");
  }
  await app.eval(`globalThis.exportWorker = new Worker("data:text/javascript," +
    encodeURIComponent("__sk_std.power.power.keepAwake({level:'display',reason:'Offline export'})"), {name:"export"}); "started"`);
  const shared = await awaitValue(holds, (list) => list.length === 2);
  expect(shared).toContainEqual(expect.objectContaining({ owner: "worker:export", reason: "Offline export" }));
  await app.eval("location.reload(); 'asked'");
  expect(await awaitValue(holds, (list) => list.length === 0)).toEqual([]);
  if (sway) expect(await awaitValue(swayInhibited, (value) => value === false)).toBe(false);
});

test("observes CPU pressure with native records and the W3C API shape", async () => {
  const shape = await js<{
    sources: string[];
    frozen: boolean;
    immediate: number;
    queued: number;
  }>(`(() => {
    globalThis.pressureRecords = [];
    globalThis.badObserve = [];
    globalThis.pressureObserver = new PressureObserver(function (records, observer) {
      if (observer !== pressureObserver) throw new Error("wrong observer");
      for (const record of records) {
        pressureRecords.push({ ...record.toJSON(), branded: record instanceof PressureRecord && record.source === "cpu" });
      }
    });
    pressureObserver.observe("gpu").catch(e => badObserve.push(e.name));
    pressureObserver.observe("cpu", { sampleInterval: -1 }).catch(e => badObserve.push(e.name));
    pressureObserver.observe("cpu", { sampleInterval: 1000 });
    return {
      sources: PressureObserver.knownSources,
      frozen: Object.isFrozen(PressureObserver.knownSources),
      immediate: pressureRecords.length,
      queued: pressureObserver.takeRecords().length,
    };
  })()`);
  expect(shape).toEqual({
    sources: ["cpu"],
    frozen: true,
    immediate: 0,
    queued: 0,
  });
  const records = await awaitValue(
    () => js<{ source: string; state: string; time: number; branded: boolean }[]>("pressureRecords"),
    (v) => v.length >= 2,
  );
  expect(records.length).toBeGreaterThanOrEqual(2);
  expect(records[0]?.source).toBe("cpu");
  expect(states).toContain(records[0]?.state ?? "");
  expect(records[0]?.time).toBeGreaterThan(0);
  expect((records[1]?.time ?? 0) - (records[0]?.time ?? 0)).toBeGreaterThanOrEqual(1000);
  expect(records[0]?.branded).toBe(true);
  expect(await js<string[]>("badObserve")).toEqual(["TypeError", "TypeError"]);
  await app.eval(`pressureObserver.unobserve("cpu"); "ok"`);
  expect(await js<unknown[]>("pressureObserver.takeRecords()")).toEqual([]);
});

test("updates stylesheets and matchMedia change events via power emulation", async () => {
  const native = (await app.send("power")) as {
    scheme: string;
    pressure: string;
    onBattery: boolean;
  };
  expect(schemes).toContain(native.scheme);
  expect(states).toContain(native.pressure);
  expect(typeof native.onBattery).toBe("boolean");
  await app.send("power", { scheme: "balanced", pressure: "nominal" });
  await awaitValue(() => js<boolean>(`matchMedia("(currently-power-scheme: balanced)").matches`), Boolean);
  expect(
    await js<boolean>(`(() => {
    globalThis.powerChanges = [];
    for (const query of ["(currently-power-scheme: saving)", "(currently-compute-pressure: critical)"]) {
      matchMedia(query).addEventListener("change", (e) => powerChanges.push([e.media, e.matches]));
    }
    return matchMedia("(currently-power-scheme)").matches;
  })()`),
  ).toBe(true);
  await app.send("power", { scheme: "saving", pressure: "critical" });
  const active = await awaitValue(
    () => js<[string, boolean][]>("powerChanges"),
    (v) => v.length >= 2,
  );
  expect(active).toEqual([
    ["(currently-power-scheme: saving)", true],
    ["(currently-compute-pressure: critical)", true],
  ]);
  const color = () => js<string>(`getComputedStyle(document.getElementById("power")).color`);
  expect(await awaitValue(color, (v) => v === "rgb(90, 100, 110)")).toBe("rgb(90, 100, 110)");
  await app.send("power", { scheme: "performance", pressure: "fair" });
  expect(await awaitValue(color, (v) => v === "rgb(10, 20, 30)")).toBe("rgb(10, 20, 30)");
  expect(await js<[string, boolean][]>("powerChanges.slice(2)")).toEqual([
    ["(currently-power-scheme: saving)", false],
    ["(currently-compute-pressure: critical)", false],
  ]);
  const reset = (await app.send("power", {
    scheme: "system",
    pressure: "system",
  })) as {
    schemeOverride: unknown;
    pressureOverride: unknown;
  };
  expect(reset.schemeOverride).toBeNull();
  expect(reset.pressureOverride).toBeNull();
});

test.if(WINDOWS)("defers pressure notification while the window is minimized", async () => {
  await app.send("power", { pressure: "nominal" });
  await app.eval(`globalThis.whileVisible = [];
    globalThis.visibleObserver = new PressureObserver(records => whileVisible.push(...records.map(r => r.state)));
    visibleObserver.observe("cpu"); "ok"`);
  await awaitValue(
    () => js<string[]>("whileVisible"),
    (v) => v.at(-1) === "nominal",
  );
  await app.eval(`__SK_WINDOW__.appWindow.minimize(); "ok"`);
  expect(await awaitValue(() => js<boolean>("document.hidden"), Boolean)).toBe(true);
  await app.send("power", { pressure: "critical" });
  await Bun.sleep(500);
  expect(await js<string[]>("whileVisible")).toEqual(["nominal"]);
  await app.eval(`__SK_WINDOW__.appWindow.restore(); "ok"`);
  expect(
    await awaitValue(
      () => js<string[]>("whileVisible"),
      (v) => v.at(-1) === "critical",
    ),
  ).toEqual(["nominal", "critical"]);
  await app.eval(`visibleObserver.disconnect(); "ok"`);
  await app.send("power", { pressure: "system" });
});
