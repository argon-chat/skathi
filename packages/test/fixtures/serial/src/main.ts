import { createApp, h } from "@skathi-native/runtime";
import { serial, type SerialError, type SerialPort, type SerialPortEvent } from "skathi:serial";

const text = new TextDecoder();

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as SerialError).code ?? (e as Error).name;
  }
};

async function line(port: SerialPort): Promise<string> {
  let out = "";
  while (!out.endsWith("\n")) {
    const got = await port.read(1, { timeout: 3000 });
    if (got.length === 0) throw new Error(`the board went silent after ${JSON.stringify(out)}`);
    out += text.decode(got);
  }
  return out.trim();
}

async function info(port: SerialPort): Promise<Record<string, unknown>> {
  await new Promise<void>((r) => setTimeout(r, 50));
  await port.write("info\n");
  return JSON.parse(await line(port)) as Record<string, unknown>;
}

async function run(path: string) {
  const listed = (await serial.list()).find((p) => p.path === path || p.aliases.includes(path));
  const byInfo = await code(async () => listed && (await serial.open(listed, { baudRate: 9600 })).close());
  const forbidden = await code(() => serial.open(path.replace(/\d+$/, "") + "x/../y", { baudRate: 9600 }));
  const noBaud = await code(() => serial.open(path, {} as { baudRate: number }));
  const rs485 = await code(() => serial.open(path, { baudRate: 9600, rs485: {} }));
  const afterRs485 = await code(async () => (await serial.open(path, { baudRate: 9600 })).close());

  const port = await serial.open(path, { baudRate: 57600, dataBits: 7, parity: "even", stopBits: 2 });
  const opened = { ...port.settings };
  const board = await info(port);
  const busy = await code(() => serial.open(path, { baudRate: 9600 }));

  await port.setSignals({ dataTerminalReady: false, requestToSend: false });
  const lowered = await info(port);
  const signals = Object.keys(await port.getSignals()).sort();

  const applied = await port.configure({ baudRate: 250000, dataBits: 8, parity: "none", stopBits: 1 });
  const reconfigured = await info(port);

  const waiting = port.read(3, { exact: true, timeout: 5000 });
  await port.write("echo 4\n");
  const ok = text.decode(await waiting);
  await port.write(Uint8Array.of(0, 255, 127, 128));
  const echoed = Array.from(await port.read(4, { exact: true, timeout: 5000 }));

  const started = performance.now();
  const silent = (await port.read(16, { timeout: 300 })).length;
  const waited = performance.now() - started;

  await port.write("send 30 10 150\n");
  const first = (await port.read(64, { timeout: 5000, idle: 60 })).length;
  const rest = (await port.read(64, { timeout: 5000, idle: 400 })).length;

  const reader = port.readable.getReader();
  const locked = await code(() => port.read(1, { timeout: 10 }));
  await port.write("send 20 20 0\n");
  let streamed = 0;
  while (streamed < 20) streamed += (await reader.read()).value?.length ?? 0;
  reader.releaseLock();
  await port.write("send 5 5 0\n");
  const afterStream = (await port.read(5, { exact: true, timeout: 5000 })).length;

  const writer = port.writable.getWriter();
  const writeLocked = await code(() => port.write("x"));
  await writer.write("echo 2\n");
  await writer.write(Uint8Array.of(7, 8));
  writer.releaseLock();
  const viaWriter = text.decode(await port.read(5, { exact: true, timeout: 5000 }));

  const seen: string[] = [];
  const connected = (e: SerialPortEvent) => seen.push(`connect ${e.port.path} ${e.port.usb?.serialNumber}`);
  serial.addEventListener("connect", connected);
  serial.ondisconnect = (e) => seen.push(`disconnect ${e.port.path} ${e.port.usb?.serialNumber}`);

  let told = 0;
  port.addEventListener("disconnect", () => told++);
  await port.write("unplug 2500\n");
  await line(port);
  const lost = await code(() => port.read(1));
  await new Promise<void>((r) => setTimeout(r, 200));
  const after = await code(() => port.write("x"));
  await port.close();

  let back = "";
  for (const end = Date.now() + 15000; Date.now() < end; await new Promise<void>((r) => setTimeout(r, 200))) {
    back = await code(async () => {
      await using again = await serial.open(path, { baudRate: 115200 });
      await info(again);
    });
    if (back === "ok") break;
  }
  const reopened = await code(async () => (await serial.open(path, { baudRate: 115200 })).close());
  for (const end = Date.now() + 5000; seen.length < 2 && Date.now() < end;) {
    await new Promise<void>((r) => setTimeout(r, 100));
  }
  serial.removeEventListener("connect", connected);
  serial.ondisconnect = null;

  return {
    usb: listed?.usb,
    byInfo,
    seen,
    forbidden,
    noBaud,
    rs485,
    afterRs485,
    opened,
    board,
    busy,
    lowered,
    signals,
    applied,
    reconfigured,
    ok,
    echoed,
    silent,
    waited,
    first,
    rest,
    locked,
    streamed,
    afterStream,
    writeLocked,
    viaWriter,
    told,
    lost,
    after,
    back,
    reopened,
  };
}

const state: { result: string | null; held: SerialPort | null } = { result: null, held: null };

Object.assign(globalThis, {
  __SK_TEST_SERIAL__: {
    get result() {
      return state.result;
    },
    start(path: string) {
      run(path).then(
        (result) => (state.result = JSON.stringify({ result })),
        (e: unknown) => (state.result = JSON.stringify({ failed: String(e), code: (e as SerialError).code })),
      );
    },
    hold(path: string) {
      state.result = null;
      void code(async () => (state.held = await serial.open(path, { baudRate: 115200 }))).then(
        (c) => (state.result = c),
      );
    },
    listen() {
      serial.onconnect = () => {};
    },
    get listening() {
      return serial.onconnect !== null;
    },
    open(path: string) {
      state.result = null;
      void code(async () => (await serial.open(path, { baudRate: 115200 })).close()).then((c) => (state.result = c));
    },
  },
});

createApp({ render: () => h("div", { id: "ready" }, "serial") }).mount();
