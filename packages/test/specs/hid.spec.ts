// Against the board flashed from `tools/usb-probe`, when SK_SERIAL_BOARD names its CDC port.

import { afterAll, expect, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

const BOARD = process.env.SK_SERIAL_BOARD;

interface Collection {
  usagePage: number;
  usage: number;
  input: number[];
  output: number[];
  feature: number[];
}

/** What `packages/test/fixtures/hid` reports when every step ran. */
interface Run {
  result: {
    listed: number;
    collections: Collection[];
    opened: Collection[];
    busy: string;
    echoed: { id: number; same: boolean; dropped: number }[];
    feature: number[];
    short: number[];
    invalid: string[];
    streamed: { id: number; counter: number; length: number; dropped: number }[];
    descriptor: string;
    filtered: string;
    closed: string;
    unplugged: string;
    afterUnplug: string;
    returned: string;
    reopened: string;
  };
}

/** The fixture writes `{ result }` when it ran to the end and `{ failed }` when a step threw. */
function isRun(v: unknown): v is Run {
  if (typeof v !== "object" || v === null || "failed" in v || !("result" in v)) return false;
  const r = v.result;
  return typeof r === "object" && r !== null && "streamed" in r && Array.isArray(r.streamed);
}
const apps: SkApp[] = [];
afterAll(async () => {
  for (const a of apps) await a.close();
});

test.if(!!BOARD)(
  "skathi:hid talks to the board: echo, feature reports, a stream of input reports, unplug",
  async () => {
    const app = await launch({ app: "packages/test/fixtures/hid", window: [420, 300], label: "hid" });
    apps.push(app);
    await app.locator("#ready").waitFor();
    await app.eval(`__SK_TEST_HID__.start(${JSON.stringify(BOARD)}); 1`);
    let raw = "null";
    for (const end = Date.now() + 90_000; raw === "null" && Date.now() < end; await Bun.sleep(100)) {
      raw = String(await app.eval("String(__SK_TEST_HID__.result)"));
    }
    const f: unknown = JSON.parse(raw);
    if (!isRun(f)) throw new Error(`the fixture did not finish: ${raw}`);
    const r = f.result;
    const vendor = { usagePage: 0xff00, usage: 1, input: [1, 2], output: [1], feature: [3, 4] };
    expect(r.listed).toBe(1);
    expect(r.collections).toEqual([vendor]);
    expect(r.opened).toEqual([vendor]);
    expect(r.busy).toBe("EBUSY");
    expect(r.echoed).toEqual([{ id: 1, same: true, dropped: 0 }]);
    expect(r.feature).toEqual(Array.from({ length: 16 }, (_, i) => 0xa0 + i));
    expect(r.short).toEqual([0xa0, 0xa1, 0xa2, 0xa3]);
    expect(r.invalid).toEqual(["EINVAL", "EINVAL", "EINVAL", "EINVAL"]);
    expect(r.streamed).toHaveLength(5);
    const first = r.streamed[0]?.counter ?? -1;
    for (const [i, s] of r.streamed.entries()) {
      expect(s).toMatchObject({ id: 2, length: 4, dropped: 0 });
      expect(s.counter).toBe(first + i);
    }
    expect(r.descriptor).toBe(process.platform === "win32" ? "ENOTSUP" : "ok");
    expect([r.filtered, r.closed]).toEqual(["ok", "EIO"]);
    expect([r.unplugged, r.afterUnplug]).toEqual(["disconnect", "ENODEV"]);
    expect([r.returned, r.reopened]).toEqual(["SKPROBE01", "ok"]);
  },
  120_000,
);
