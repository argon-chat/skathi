// skathi:fs, image, process, network and ffi inside a Web Worker, against a server this process runs.

import { afterAll, expect, test } from "bun:test";
import type { TCPSocketListener } from "bun";
import { execFileSync } from "node:child_process";
import { readdirSync, readlinkSync, realpathSync, renameSync, rmSync } from "node:fs";
import { dirname } from "node:path";
import { killTree, launch, LINUX, needs, WINDOWS, type SkApp } from "../src/index";

const IO = await needs("fs", "process", "ffi", "sockets", "network");
const it = IO ? test : test.skip;
const T = 60_000;

const apps: SkApp[] = [];
const servers: TCPSocketListener<unknown>[] = [];
const started: number[] = [];
afterAll(async () => {
  for (const s of servers) s.stop(true);
  for (const pid of started) killTree(pid);
  for (const a of apps) await a.close();
});

let app: SkApp | null = null;
async function start() {
  if (app) return app;
  app = await launch({
    app: "packages/test/fixtures/workers-io/src/main.ts",
    window: [360, 200],
    label: "workers-io",
    env: { SK_NETWORK: "fake" },
  });
  apps.push(app);
  await app.locator("#ready").waitFor();
  return app;
}

async function result(call: string, ms = 30_000): Promise<unknown> {
  const a = await start();
  await a.eval(`__SK_TEST_WORKERS_IO__.${call}; 1`);
  let raw = "null";
  for (const end = Date.now() + ms; raw === "null" && Date.now() < end; await Bun.sleep(25)) {
    raw = String(await a.eval("String(__SK_TEST_WORKERS_IO__.result)"));
  }
  const f = JSON.parse(raw) as { result?: unknown; failed?: string } | null;
  expect(f?.failed).toBeUndefined();
  return f?.result;
}

function echoServer() {
  const server = Bun.listen({
    hostname: "127.0.0.1",
    port: 0,
    socket: { data: (s, data) => void s.write(data) },
  });
  servers.push(server);
  return server;
}

const alive = (pid: number) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

/** Whether the app process still has `path` open. */
function open(pid: number, path: string): boolean {
  if (WINDOWS) {
    // Windows refuses to rename a folder while a file in it is open.
    const folder = dirname(path);
    try {
      renameSync(folder, `${folder}.moved`);
      renameSync(`${folder}.moved`, folder);
      return false;
    } catch {
      return true;
    }
  }
  if (LINUX) {
    const fds = `/proc/${pid}/fd`;
    const real = realpathSync(path);
    return readdirSync(fds).some((fd) => {
      try {
        return readlinkSync(`${fds}/${fd}`) === real;
      } catch {
        return false;
      }
    });
  }
  return execFileSync("lsof", ["-p", String(pid)], { windowsHide: true, encoding: "utf8" }).includes(path);
}

async function until(done: () => boolean, ms = 15_000): Promise<boolean> {
  for (const end = Date.now() + ms; Date.now() < end; await Bun.sleep(50)) if (done()) return true;
  return done();
}

it(
  "a worker reads, writes, walks and watches files, decodes an image, runs a program, calls C and connects",
  async () => {
    const server = echoServer();
    const got = (await result(`run(${server.port})`)) as { report: Record<string, unknown> };
    expect(got.report).toEqual({
      fs: { read: "hello from a worker", walked: ["a.txt", "sub", "sub/b.txt"], watched: true },
      image: { size: [2, 1], pixels: [255, 0, 0, 255, 0, 0, 255, 255] },
      process: { stdout: "from bun", code: 0 },
      ffi: {
        strlen: "5",
        abs: 7,
        sorted: [3, 2, 1],
        pool: WINDOWS ? { calls: 3 } : null,
      },
      network: { echo: "ping", online: "boolean", type: "string" },
    });
  },
  T,
);

it(
  "a worker reads the TCP echo of its own write",
  async () => {
    const server = echoServer();
    expect(await result(`echo(${server.port})`)).toEqual({ echo: "ping" });
  },
  T,
);

it(
  "a worker hears the network change as the page does",
  async () => {
    const got = (await result("listen()")) as { heard: string[] };
    expect(got.heard).toContain("change");
  },
  T,
);

it(
  "terminate() closes a worker's open file and ends the program it ran with exec",
  async () => {
    const a = await start();
    const held = (await result("hold()")) as { pid: number; path: string };
    expect(held.pid).toBeGreaterThan(0);
    started.push(held.pid);
    expect(alive(held.pid)).toBe(true);
    expect(open(a.pid, held.path)).toBe(true);
    await a.eval("__SK_TEST_WORKERS_IO__.release(); 1");
    expect(await until(() => !alive(held.pid))).toBe(true);
    expect(await until(() => !open(a.pid, held.path))).toBe(true);
    rmSync(dirname(held.path), { recursive: true, force: true });
  },
  T,
);
