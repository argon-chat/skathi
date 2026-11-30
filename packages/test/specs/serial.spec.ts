// Against the board flashed from `tools/serial-probe`, when SK_SERIAL_BOARD names its port.

import { afterAll, expect, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

const BOARD = process.env.SK_SERIAL_BOARD;
const apps: SkApp[] = [];
afterAll(async () => {
  for (const a of apps) await a.close();
});

async function start() {
  const app = await launch({ app: "packages/test/fixtures/serial", window: [420, 300], label: "serial" });
  apps.push(app);
  await app.locator("#ready").waitFor();
  return app;
}

test.if(!!BOARD)(
  "skathi:serial talks to the board: settings, lines, reads, streams, unplug",
  async () => {
    const app = await start();
    await app.eval(`__SK_TEST_SERIAL__.start(${JSON.stringify(BOARD)}); 1`);
    let raw = "null";
    for (const end = Date.now() + 90_000; raw === "null" && Date.now() < end; await Bun.sleep(100)) {
      raw = String(await app.eval("String(__SK_TEST_SERIAL__.result)"));
    }
    const f = JSON.parse(raw);
    expect(f.failed).toBeUndefined();
    const r = f.result;
    expect(r.usb).toMatchObject({ vendorId: 0x1209, productId: 0x0001, serialNumber: "SKPROBE01", interface: 0 });
    expect(r.byInfo).toBe("ok");
    expect(r.seen).toHaveLength(2);
    expect(r.seen[0]).toMatch(/^disconnect .* SKPROBE01$/);
    expect(r.seen[1]).toMatch(/^connect .* SKPROBE01$/);
    expect(r.forbidden).toBe("EFORBIDDEN");
    expect(r.noBaud).toBe("TypeError");
    expect([r.rs485, r.afterRs485]).toEqual(["ENOTSUP", "ok"]);
    const first = { baudRate: 57600, dataBits: 7, parity: "even", stopBits: 2 };
    expect(r.opened).toEqual({ ...first, flowControl: "none" });
    expect(r.board).toMatchObject({ ...first, stopBits: "2", dtr: true, rts: true });
    expect(r.busy).toBe("EBUSY");
    expect(r.lowered).toMatchObject({ dtr: false, rts: false });
    expect(r.signals).toEqual(["clearToSend", "dataCarrierDetect", "dataSetReady", "ringIndicator"]);
    const second = { baudRate: 250000, dataBits: 8, parity: "none", stopBits: 1 };
    expect(r.applied).toEqual({ ...second, flowControl: "none" });
    expect(r.reconfigured).toMatchObject({ ...second, stopBits: "1" });
    expect(r.ok).toBe("ok\n");
    expect(r.echoed).toEqual([0, 255, 127, 128]);
    expect(r.silent).toBe(0);
    expect(r.waited).toBeGreaterThanOrEqual(280);
    expect([r.first, r.rest]).toEqual([10, 20]);
    expect(r.locked).toBe("ELOCKED");
    expect([r.streamed, r.afterStream]).toEqual([20, 5]);
    expect(r.writeLocked).toBe("ELOCKED");
    expect(r.viaWriter).toBe("ok\n\x07\b");
    expect(r.told).toBe(1);
    expect([r.lost, r.after]).toEqual(["ENODEV", "ENODEV"]);
    expect([r.back, r.reopened]).toEqual(["ok", "ok"]);
  },
  120_000,
);

test.if(!!BOARD)(
  "a usb rule lists and opens the board by its ids alone",
  async () => {
    const app = await launch({ app: "packages/test/fixtures/serial-usb", window: [420, 300], label: "serial-usb" });
    apps.push(app);
    await app.locator("#ready").waitFor();
    await app.eval(`__SK_TEST_SERIAL_USB__.start(${JSON.stringify(BOARD)}); 1`);
    let raw = "null";
    for (const end = Date.now() + 20_000; raw === "null" && Date.now() < end; await Bun.sleep(100)) {
      raw = String(await app.eval("String(__SK_TEST_SERIAL_USB__.result)"));
    }
    const f = JSON.parse(raw);
    expect(f.failed).toBeUndefined();
    expect(f.result).toEqual({ listed: ["SKPROBE01"], opened: "ok", byInfo: "ok" });
  },
  60_000,
);

test.if(!!BOARD)(
  "a page reload closes the ports the old page held",
  async () => {
    const app = await start();
    const ask = async (what: "hold" | "open") => {
      await app.eval(`__SK_TEST_SERIAL__.${what}(${JSON.stringify(BOARD)}); 1`);
      let answer = "null";
      for (const end = Date.now() + 10_000; answer === "null" && Date.now() < end; await Bun.sleep(50)) {
        answer = String(await app.eval("String(__SK_TEST_SERIAL__.result)"));
      }
      return answer;
    };
    await app.eval("__SK_TEST_SERIAL__.listen(); 1");
    expect(await app.eval("__SK_TEST_SERIAL__.listening")).toBe(true);
    expect(await ask("hold")).toBe("ok");
    expect(await ask("open")).toBe("EBUSY");
    await app.eval(`(() => { globalThis.oldSerialPage = 1; location.reload(); return "asked"; })()`);
    for (const end = Date.now() + 10_000; Date.now() < end; await Bun.sleep(50)) {
      if ((await app.eval("typeof globalThis.oldSerialPage")) === "undefined") break;
    }
    await app.locator("#ready").waitFor();
    expect(await app.eval("__SK_TEST_SERIAL__.listening")).toBe(false);
    expect(await ask("open")).toBe("ok");
  },
  60_000,
);
