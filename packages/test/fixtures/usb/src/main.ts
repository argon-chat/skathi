import { createApp, h } from "@skathi-native/runtime";
import { serial } from "skathi:serial";
import { usb, type UsbControlSetup, type UsbDevice, type UsbDeviceInfo, type UsbError } from "skathi:usb";

const VENDOR = 3;
const ECHO = 0x01;
const STALL_IN = 0x05;
const COUNTERS = 0x07;

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as UsbError).code ?? (e as Error).name;
  }
};

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

/** Tells the board's CDC port `line`, waiting for the port while the board restarts. */
async function command(port: string, line: string) {
  for (const end = Date.now() + 20_000; ; await sleep(250)) {
    try {
      const p = await serial.open(port, { baudRate: 115200 });
      try {
        await p.write(`${line}\n`);
        await p.drain();
      } finally {
        await p.close().catch(() => undefined);
      }
      return;
    } catch (e) {
      if (Date.now() > end) throw e;
    }
  }
}

const theBoard = (d: UsbDeviceInfo) => d.interfaces.some((i) => i.interfaceNumber === VENDOR);

async function waitForBoard(): Promise<UsbDeviceInfo> {
  for (const end = Date.now() + 20_000; ; await sleep(200)) {
    const found = (await usb.list({ serialNumber: "SKPROBE01" })).find(theBoard);
    if (found) return found;
    if (Date.now() > end) throw new Error("the board did not come back");
  }
}

const listed = async () => (await usb.list({ serialNumber: "SKPROBE01" })).length > 0;

/** The board once it is back for good: the firmware attaches for a moment at boot before it stays off the bus. */
async function back(): Promise<UsbDeviceInfo> {
  for (const end = Date.now() + 20_000; ;) {
    const found = await waitForBoard();
    const since = Date.now();
    while ((await listed()) && Date.now() - since < 1000) await sleep(100);
    if (Date.now() - since >= 1000) return found;
    if (Date.now() > end) throw new Error("the board did not stay on the bus");
  }
}

function next<T>(subscribe: (resolve: (v: T) => void) => void, ms: number): Promise<T | "timeout"> {
  return new Promise((done) => {
    const timer = setTimeout(() => done("timeout"), ms);
    subscribe((v) => {
      clearTimeout(timer);
      done(v);
    });
  });
}

const vendor = (request: number, value = 0): UsbControlSetup => ({
  requestType: "vendor",
  recipient: "interface",
  request,
  value,
  index: VENDOR,
});

const request = (d: UsbDevice, req: number) => d.controlTransferOut(vendor(req), undefined, { timeout: 2000 });

/** Waits until the board answers a harmless request after coming back on the bus. */
async function ready(d: UsbDevice) {
  for (const end = Date.now() + 20_000; ; await sleep(50)) {
    try {
      await d.controlTransferIn(vendor(COUNTERS), 8, { timeout: 500 });
      return;
    } catch (e) {
      if (Date.now() > end) throw e;
    }
  }
}

async function run(port: string) {
  // A restart, so no endpoint is left halted or full from an earlier run.
  await command(port, "offbus 1000");
  for (const end = Date.now() + 20_000; await listed(); await sleep(100)) {
    if (Date.now() > end) throw new Error("the board did not leave the bus");
  }
  const info = await back();
  const vendorInfo = info.interfaces.find((i) => i.interfaceNumber === VENDOR);

  const device = await usb.open(info);
  const busy = await code(() => usb.open(info));
  const alternate = device.configuration?.interfaces.find((i) => i.interfaceNumber === VENDOR)?.alternates[0];
  const endpoints = (alternate?.endpoints ?? []).map((e) => `${e.direction}:${e.type}:${e.packetSize}`);
  const ep = alternate?.endpoints[0]?.endpointNumber ?? 0;

  const early = await code(() => request(device, ECHO));
  const forbidden = [await code(() => device.claimInterface(0)), await code(() => device.claimInterface(2))];
  await device.claimInterface(VENDOR);
  await ready(device);
  const setConfiguration: UsbControlSetup = {
    requestType: "standard",
    recipient: "device",
    request: 0x09,
    value: 1,
    index: 0,
  };
  const configure = [
    await code(() => device.controlTransferOut(setConfiguration)),
    await code(() => device.controlTransferIn(setConfiguration, 2)),
  ];

  await request(device, ECHO);
  const data = Uint8Array.from({ length: 100 }, (_, i) => i);
  await device.transferOut(ep, data, { timeout: 2000 });
  const parts = [
    await device.transferIn(ep, 10, { timeout: 2000 }),
    await device.transferIn(ep, 100, { timeout: 2000 }),
    await device.transferIn(ep, 100, { timeout: 2000 }),
  ];
  const echoed = parts.map((p) => p.length);
  const same = parts.flatMap((p) => [...p]).join() === [...data].join();
  const raw = await device.controlTransferIn(vendor(COUNTERS), 8, { timeout: 2000 });
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const counters = [view.getUint32(0, true), view.getUint32(4, true)];

  const timedOut = await code(() => device.transferIn(ep, 64, { timeout: 200 }));
  const controller = new AbortController();
  setTimeout(() => controller.abort(), 100);
  const aborted = await code(() => device.transferIn(ep, 64, { signal: controller.signal }));
  const already = await code(() => device.transferIn(ep, 64, { signal: AbortSignal.abort() }));

  await request(device, STALL_IN);
  const stalled = await code(() => device.transferIn(ep, 64, { timeout: 2000 }));
  await device.clearHalt("in", ep);
  await request(device, ECHO);
  await device.transferOut(ep, new Uint8Array(8).fill(9));
  const recovered = [...(await device.transferIn(ep, 64, { timeout: 2000 }))];

  const lost = next<string>((resolve) => (device.ondisconnect = () => resolve("disconnect")), 15_000);
  const returning = next<string>(
    (resolve) => usb.addEventListener("connect", (e) => resolve(e.device.serialNumber ?? "?"), { once: true }),
    25_000,
  );
  const pending = code(() => device.transferIn(ep, 64));
  await command(port, "offbus 1500");
  const unplugged = await lost;
  const pendingAfterUnplug = await pending;
  const afterUnplug = await code(() => device.transferOut(ep, data));
  await device.close();
  const returned = await returning;

  const again = await usb.open(await back());
  await again.claimInterface(VENDOR);
  await ready(again);
  await request(again, ECHO);
  await again.transferOut(ep, new Uint8Array(70).fill(5));
  const reopened = (await again.transferIn(ep, 70, { timeout: 2000 })).length;
  const reset = await code(() => again.reset());
  await again.close();
  const closed = await code(() => again.transferIn(ep, 8));

  return {
    listed: { cls: vendorInfo?.interfaceClass, driver: vendorInfo?.driver?.toLowerCase() },
    busy,
    endpoints,
    early,
    forbidden,
    configure,
    echoed,
    same,
    counters,
    timedOut,
    aborted,
    already,
    stalled,
    recovered,
    unplugged,
    pendingAfterUnplug,
    afterUnplug,
    returned,
    reopened,
    reset,
    closed,
  };
}

const state: { result: string | null } = { result: null };

Object.assign(globalThis, {
  __SK_TEST_USB__: {
    get result() {
      return state.result;
    },
    start(port: string) {
      run(port).then(
        (result) => (state.result = JSON.stringify({ result })),
        (e: unknown) => (state.result = JSON.stringify({ failed: String(e), code: (e as UsbError).code })),
      );
    },
  },
});

createApp({ render: () => h("div", { id: "ready" }, "usb") }).mount();
