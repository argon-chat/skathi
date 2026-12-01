// TcpSocket against servers this process runs with Bun.listen on 127.0.0.1.

import { afterAll, expect, test } from "bun:test";
import type { Socket, TCPSocketListener } from "bun";
import { launch, needs, type SkApp } from "../src/index";

const it = (await needs("sockets")) ? test : test.skip;
const T = 60_000;

const apps: SkApp[] = [];
const servers: TCPSocketListener<unknown>[] = [];
afterAll(async () => {
  for (const s of servers) s.stop(true);
  for (const a of apps) await a.close();
});

async function start(fixture = "sockets") {
  const app = await launch({ app: `packages/test/fixtures/${fixture}`, window: [420, 300], label: fixture });
  apps.push(app);
  await app.locator("#ready").waitFor();
  return app;
}

async function ask(app: SkApp, call: string, global = "__SK_TEST_SOCKETS__", ms = 20_000) {
  await app.eval(`${global}.${call}; 1`);
  let raw = "null";
  for (const end = Date.now() + ms; raw === "null" && Date.now() < end; await Bun.sleep(25)) {
    raw = String(await app.eval(`String(${global}.result)`));
  }
  return raw;
}

async function result(app: SkApp, call: string) {
  const f = JSON.parse(await ask(app, call));
  expect(f.failed).toBeUndefined();
  return f.result;
}

function echoServer() {
  const pending = new Map<Socket<unknown>, Uint8Array[]>();
  const flush = (s: Socket<unknown>) => {
    const q = pending.get(s) ?? [];
    while (q.length > 0) {
      const head = q[0]!;
      const n = s.write(head);
      if (n < head.length) {
        q[0] = head.subarray(Math.max(n, 0));
        return;
      }
      q.shift();
    }
  };
  const server = Bun.listen({
    hostname: "127.0.0.1",
    port: 0,
    socket: {
      open: (s) => void pending.set(s, []),
      data(s, data) {
        pending.get(s)!.push(new Uint8Array(data));
        flush(s);
      },
      drain: flush,
      close: (s) => void pending.delete(s),
    },
  });
  servers.push(server);
  return server;
}

it(
  "bytes and strings echo back whole, past the read-ahead, and the addresses are the real ones",
  async () => {
    const app = await start();
    const server = echoServer();
    const r = await result(app, `echo(${server.port}, ${700 * 1024})`);
    expect(r.same).toBe(true);
    expect(r.remote).toEqual({ address: "127.0.0.1", port: server.port, family: "ipv4" });
    expect(r.local).toBe("127.0.0.1");
    expect(r.tls).toBeNull();
  },
  T,
);

it(
  "after the app closes its side the server still answers, and closed settles",
  async () => {
    const app = await start();
    const seen = new Map<Socket<unknown>, number>();
    const server = Bun.listen({
      hostname: "127.0.0.1",
      port: 0,
      allowHalfOpen: true,
      socket: {
        open: (s) => void seen.set(s, 0),
        data: (s, d) => void seen.set(s, (seen.get(s) ?? 0) + d.length),
        end(s) {
          s.write(`got ${seen.get(s)}`);
          s.end();
        },
      },
    });
    servers.push(server);
    expect(await result(app, `halfClose(${server.port})`)).toEqual({ answer: "got 17", closed: "ok" });
  },
  T,
);

it(
  "a destination is refused without a rule, outside the rules, and by a closed port",
  async () => {
    const server = echoServer();
    const none = await start("sockets-none");
    expect(await ask(none, `connect(${server.port})`, "__SK_TEST_SOCKETS_NONE__")).toBe("EFORBIDDEN");

    const app = await start();
    expect(await result(app, `connect("localhost", ${server.port})`)).toBe("EFORBIDDEN");
    expect(await result(app, `connect("127.0.0.2", ${server.port})`)).toBe("EFORBIDDEN");
    expect(await result(app, `connect("127.0.0.1", ${server.port})`)).toBe("ok");

    // Another program could take the port in between; Bun cannot bind without listening.
    const closed = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
    const port = closed.port;
    closed.stop(true);
    expect(await result(app, `connect("127.0.0.1", ${port})`)).toBe("ECONNREFUSED");
  },
  T,
);

it(
  "bad options reject, and a signal aborts before and while connecting",
  async () => {
    const app = await start();
    let open = 0;
    let closed = 0;
    const server = Bun.listen({
      hostname: "127.0.0.1",
      port: 0,
      socket: { open: () => void open++, close: () => void closed++, data() {} },
    });
    servers.push(server);
    expect(await result(app, `options(${server.port})`)).toEqual({
      huge: "RangeError",
      short: "RangeError",
      past: "RangeError",
      negative: "RangeError",
      unspecified: "TypeError",
      setPast: "RangeError",
      setMost: "ok",
      setOff: "ok",
    });
    expect(await result(app, `abort(${server.port})`)).toEqual({ before: "reason", during: "reason" });
    for (const end = Date.now() + 5_000; closed < open && Date.now() < end;) await Bun.sleep(25);
    expect(closed).toBe(open);
  },
  T,
);

it(
  "a page reload closes the sockets the old page held",
  async () => {
    const app = await start();
    let open = 0;
    let closed = 0;
    const server = Bun.listen({
      hostname: "127.0.0.1",
      port: 0,
      socket: { open: () => void open++, close: () => void closed++, data() {} },
    });
    servers.push(server);
    for (let i = 0; i < 3; i++) await result(app, `hold(${server.port})`);
    for (const end = Date.now() + 5_000; open < 3 && Date.now() < end;) await Bun.sleep(25);
    expect([open, closed]).toEqual([3, 0]);

    await app.eval(`(() => { globalThis.oldSocketsPage = 1; location.reload(); return "asked"; })()`);
    for (const end = Date.now() + 10_000; Date.now() < end; await Bun.sleep(50)) {
      if ((await app.eval("typeof globalThis.oldSocketsPage")) === "undefined") break;
    }
    await app.locator("#ready").waitFor();
    for (const end = Date.now() + 5_000; closed < 3 && Date.now() < end;) await Bun.sleep(25);
    expect(closed).toBe(3);
  },
  T,
);
