import { createApp, h } from "@skathi-native/runtime";
import { hid, type HidDevice, type HidDeviceInfo, type HidError, type HidInputReportEvent } from "skathi:hid";
import { serial } from "skathi:serial";

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as HidError).code ?? (e as Error).name;
  }
};

/** Tells the board's CDC port `line`; the board answers on it, which nothing here reads. */
async function command(port: string, line: string) {
  const p = await serial.open(port, { baudRate: 115200 });
  try {
    await p.write(`${line}\n`);
    await p.drain();
  } finally {
    await p.close().catch(() => undefined);
  }
}

/** The next `n` input reports, or what came before `ms` passed. */
function reports(device: HidDevice, n: number, ms = 5000): Promise<HidInputReportEvent[]> {
  return new Promise((done) => {
    const got: HidInputReportEvent[] = [];
    const finish = () => {
      device.removeEventListener("inputreport", on);
      clearTimeout(timer);
      done(got);
    };
    const on = (e: HidInputReportEvent) => {
      got.push(e);
      if (got.length === n) finish();
    };
    const timer = setTimeout(finish, ms);
    device.addEventListener("inputreport", on);
  });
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

const collectionOf = (d: HidDeviceInfo) =>
  d.collections.map((c) => ({
    usagePage: c.usagePage,
    usage: c.usage,
    input: [...c.inputReports],
    output: [...c.outputReports],
    feature: [...c.featureReports],
  }));

async function run(port: string) {
  const listed = await hid.list();
  const info = listed[0];
  if (!info) throw new Error("the board's HID interface is not listed");
  const device = await hid.open(info);
  const busy = await code(() => hid.open(info));

  const data = Uint8Array.from({ length: 63 }, (_, i) => (i * 3) & 0xff);
  const echo = reports(device, 1);
  await device.sendReport(1, data, { timeout: 2000 });
  const echoed = (await echo).map((e) => ({ id: e.reportId, same: e.data.join() === data.join(), dropped: e.dropped }));

  const memory = Uint8Array.from({ length: 16 }, (_, i) => 0xa0 + i);
  await device.sendFeatureReport(3, memory);
  const feature = [...(await device.receiveFeatureReport(3))];
  const short = [...(await device.receiveFeatureReport(3, { length: 4 }))];

  const invalid = [
    await code(() => device.sendReport(0, new Uint8Array(1))),
    await code(() => device.sendReport(9, new Uint8Array(1))),
    await code(() => device.sendReport(1, new Uint8Array(64))),
    await code(() => device.receiveFeatureReport(9)),
  ];

  const stream = reports(device, 5);
  await command(port, "hid send 2 5");
  const streamed = (await stream).map((e) => ({
    id: e.reportId,
    counter: new DataView(e.data.buffer, e.data.byteOffset).getUint32(0, true),
    length: e.data.length,
    dropped: e.dropped,
  }));

  const descriptor = await code(async () => {
    const d = await device.getReportDescriptor();
    if (d.length === 0) throw new Error("empty");
  });

  const filtered = await code(async () => {
    await device.close();
    await (await hid.open({ vendorId: 0x1209, usagePage: 0xff00 })).close();
  });
  const closed = await code(() => device.sendReport(1, data));

  const again = await hid.open(info);
  const lost = next<string>((resolve) => (again.ondisconnect = () => resolve("disconnect")), 10_000);
  const back = next<string>(
    (resolve) => hid.addEventListener("connect", (e) => resolve(e.device.serialNumber ?? "?"), { once: true }),
    20_000,
  );
  await command(port, "unplug 1500");
  const unplugged = await lost;
  const afterUnplug = await code(() => again.sendReport(1, data));
  const returned = await back;
  const reopened = await code(async () => (await hid.open({ vendorId: 0x1209, serialNumber: "SKPROBE01" })).close());

  return {
    listed: listed.length,
    collections: collectionOf(info),
    opened: collectionOf(device.info),
    busy,
    echoed,
    feature,
    short,
    invalid,
    streamed,
    descriptor,
    filtered,
    closed,
    unplugged,
    afterUnplug,
    returned,
    reopened,
  };
}

const state: { result: string | null } = { result: null };

Object.assign(globalThis, {
  __SK_TEST_HID__: {
    get result() {
      return state.result;
    },
    start(port: string) {
      run(port).then(
        (result) => (state.result = JSON.stringify({ result })),
        (e: unknown) => (state.result = JSON.stringify({ failed: String(e), code: (e as HidError).code })),
      );
    },
  },
});

createApp({ render: () => h("div", { id: "ready" }, "hid") }).mount();
