// Against the board flashed from `tools/usb-probe`, when SK_SERIAL_BOARD names its CDC port.

import { afterAll, expect, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

const BOARD = process.env.SK_SERIAL_BOARD;

/** What `packages/test/fixtures/usb` reports when every step ran. */
interface Run {
  result: {
    listed: { cls?: number; driver?: string };
    busy: string;
    endpoints: string[];
    early: string;
    forbidden: string[];
    configure: string[];
    echoed: number[];
    same: boolean;
    counters: number[];
    timedOut: string;
    aborted: string;
    already: string;
    stalled: string;
    recovered: number[];
    unplugged: string;
    pendingAfterUnplug: string;
    afterUnplug: string;
    returned: string;
    reopened: number;
    reset: string;
    closed: string;
  };
}

/** The fixture writes `{ result }` when it ran to the end and `{ failed }` when a step threw. */
function isRun(v: unknown): v is Run {
  if (typeof v !== "object" || v === null || "failed" in v || !("result" in v)) return false;
  const r = v.result;
  return typeof r === "object" && r !== null && "echoed" in r && Array.isArray(r.echoed);
}
const apps: SkApp[] = [];
afterAll(async () => {
  for (const a of apps) await a.close();
});

test.if(!!BOARD)(
  "skathi:usb talks to the board's vendor interface: rules, echo, stash, abort, stall, unplug",
  async () => {
    const app = await launch({ app: "packages/test/fixtures/usb", window: [420, 300], label: "usb" });
    apps.push(app);
    await app.locator("#ready").waitFor();
    await app.eval(`__SK_TEST_USB__.start(${JSON.stringify(BOARD)}); 1`);
    let raw = "null";
    for (const end = Date.now() + 100_000; raw === "null" && Date.now() < end; await Bun.sleep(100)) {
      raw = String(await app.eval("String(__SK_TEST_USB__.result)"));
    }
    const f: unknown = JSON.parse(raw);
    if (!isRun(f)) throw new Error(`the fixture did not finish: ${raw}`);
    const r = f.result;
    const windows = process.platform === "win32";
    expect(r.listed).toEqual(windows ? { cls: 0xff, driver: "winusb" } : expect.objectContaining({ cls: 0xff }));
    expect(r.busy).toBe("EBUSY");
    expect(r.endpoints.sort()).toEqual(["in:bulk:64", "out:bulk:64"]);
    expect(r.early).toBe("EINVAL");
    expect(r.configure).toEqual(["EFORBIDDEN", "EFORBIDDEN"]);
    expect(r.forbidden).toEqual(["EFORBIDDEN", "EFORBIDDEN"]);
    expect(r.echoed).toEqual([10, 54, 36]);
    expect(r.same).toBe(true);
    expect(r.counters).toEqual([100, 100]);
    expect([r.timedOut, r.aborted, r.already]).toEqual(["ETIMEDOUT", "ECANCELED", "ECANCELED"]);
    expect(r.stalled).toBe("EPIPE");
    expect(r.recovered).toEqual(Array(8).fill(9));
    expect([r.unplugged, r.pendingAfterUnplug, r.afterUnplug]).toEqual(["disconnect", "ENODEV", "ENODEV"]);
    expect([r.returned, r.reopened]).toEqual(["SKPROBE01", 70]);
    expect(r.reset).toBe(windows ? "ENOTSUP" : "ok");
    expect(r.closed).toBe("EIO");
  },
  130_000,
);
