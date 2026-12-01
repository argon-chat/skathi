import { createApp, h } from "@skathi-native/runtime";
import { TcpSocket, type SocketError } from "skathi:network";

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as SocketError).code ?? (e as Error).name;
  }
};

async function readAll(socket: TcpSocket, want = Infinity): Promise<Uint8Array> {
  const reader = socket.readable.getReader();
  const parts: Uint8Array[] = [];
  let got = 0;
  while (got < want) {
    const { value, done } = await reader.read();
    if (done || !value) break;
    parts.push(value);
    got += value.length;
  }
  reader.releaseLock();
  const out = new Uint8Array(got);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

async function echo(port: number, size: number) {
  await using socket = await TcpSocket.connect({ host: "127.0.0.1", port });
  const data = new Uint8Array(size);
  for (let i = 0; i < size; i++) data[i] = (i * 7 + (i >> 8)) & 255;
  const writer = socket.writable.getWriter();
  const third = Math.floor(size / 3);
  const sending = (async () => {
    await writer.write(data.subarray(0, third));
    await writer.write(data.buffer.slice(third, 2 * third));
    await writer.write(new DataView(data.buffer, 2 * third));
    await writer.write("é");
  })();
  const back = await readAll(socket, size + 2);
  await sending;
  let same = back.length === size + 2 && back[size] === 0xc3 && back[size + 1] === 0xa9;
  for (let i = 0; same && i < size; i++) same = back[i] === data[i];
  return {
    same,
    got: back.length,
    remote: { ...socket.remoteAddress },
    local: socket.localAddress.address,
    tls: socket.tls,
  };
}

async function halfClose(port: number) {
  const socket = await TcpSocket.connect({ host: "127.0.0.1", port });
  const writer = socket.writable.getWriter();
  await writer.write("count these bytes");
  await writer.close();
  const answer = new TextDecoder().decode(await readAll(socket));
  const closed = await code(() => socket.closed);
  return { answer, closed };
}

async function options(port: number) {
  const host = "127.0.0.1";
  const opening = (extra: Record<string, unknown>) =>
    code(async () => (await TcpSocket.connect({ host, port, ...extra })).close());
  await using socket = await TcpSocket.connect({ host, port, keepAlive: 32767 });
  return {
    huge: await opening({ keepAlive: 1e20 }),
    short: await opening({ keepAlive: 0.5 }),
    past: await opening({ keepAlive: 32768 }),
    negative: await opening({ timeout: -1 }),
    unspecified: await opening({ host: "0.0.0.0" }),
    setPast: await code(async () => socket.setKeepAlive(40000)),
    setMost: await code(async () => socket.setKeepAlive(32767)),
    setOff: await code(async () => socket.setKeepAlive(false)),
  };
}

async function abort(port: number) {
  const before = new AbortController();
  const early = new Error("early");
  before.abort(early);
  const beforeOutcome = await TcpSocket.connect({ host: "127.0.0.1", port, signal: before.signal }).then(
    () => "connected",
    (e: unknown) => (e === early ? "reason" : String(e)),
  );
  const during = new AbortController();
  const late = new Error("late");
  const connecting = TcpSocket.connect({ host: "127.0.0.1", port, signal: during.signal });
  during.abort(late);
  const duringOutcome = await connecting.then(
    () => "connected",
    (e: unknown) => (e === late ? "reason" : String(e)),
  );
  return { before: beforeOutcome, during: duringOutcome };
}

const state: { result: string | null; held: TcpSocket[] } = { result: null, held: [] };

const report = (work: Promise<unknown>) => {
  state.result = null;
  work.then(
    (result) => (state.result = JSON.stringify({ result })),
    (e: unknown) => (state.result = JSON.stringify({ failed: String(e), code: (e as SocketError).code })),
  );
};

Object.assign(globalThis, {
  __SK_TEST_SOCKETS__: {
    get result() {
      return state.result;
    },
    echo: (port: number, size: number) => report(echo(port, size)),
    halfClose: (port: number) => report(halfClose(port)),
    options: (port: number) => report(options(port)),
    abort: (port: number) => report(abort(port)),
    connect: (host: string, port: number) =>
      report(code(() => TcpSocket.connect({ host, port }).then((s) => s.close()))),
    hold: (port: number) => report(TcpSocket.connect({ host: "127.0.0.1", port }).then((s) => void state.held.push(s))),
  },
});

createApp({ render: () => h("div", { id: "ready" }, "sockets") }).mount();
