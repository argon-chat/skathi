#!/usr/bin/env bun
/**
 * sk-devtools CLI: the zero-setup way to drive a running dev host.
 *
 *   sk ctl [--dist <slot> | --app <name>] <cmd> [args...]
 *
 * Reads `<dist>/devtools.json`, sends one newline-delimited JSON request over TCP to 127.0.0.1 and
 * prints the reply. Exit code 0 on `{ok:true}`, 1 otherwise. No npm dependencies on purpose: an
 * agent driving the app through Bash should not need `bun install`.
 */

import { connect } from "node:net";
import { existsSync, readFileSync } from "node:fs";
import { resolve, dirname, join } from "node:path";
import { StringDecoder } from "node:string_decoder";
import { fileURLToPath } from "node:url";

import { buildRequest, num, usageBlock, UsageError, splitArgs } from "./commands";
import { appSlot } from "./apps";
import { follow, render, type Reply } from "./debug";

const HERE = dirname(fileURLToPath(import.meta.url));
const APP_DIST = resolve("dist", ".sk-dev");
const DEFAULT_DIST = existsSync(join(APP_DIST, "devtools.json")) ? APP_DIST : resolve(HERE, "..", "dist");
/** A wedged pump must never hang the caller. Overridable with --timeout <ms>. */
const DEFAULT_TIMEOUT_MS = 10_000;

const USAGE = `sk-devtools — drive a running Skathi dev host

  sk ctl [--dist <slot>] [--timeout <ms>] <command> [args]

commands
${usageBlock()}

options
  --dist <slot>    the dist directory the target host was launched with
                   (default: ${DEFAULT_DIST})
  --app <name>     a PACKAGED app instead (sk build): its newest live instance
                   under %TEMP%\\skathi\\apps\\<name>
  --window <id>    which of the target's OS windows the command is about
                   (\`windows\` lists them; default: the primary one)
  --hold           stay connected after the reply, until Ctrl+C or the host exits:
                   what the command holds (\`emulate\`, \`awake\`, \`rendering\`)
                   ends with its connection
  --timeout <ms>   client-side reply timeout (default ${DEFAULT_TIMEOUT_MS})
  --json           print the raw wire response instead of just \`data\`
`;

function die(message: string, code = 1): never {
  console.error(message);
  process.exit(code);
}

const { positional, flags } = splitArgs(process.argv.slice(2));
if (flags.help || positional.length === 0) {
  console.log(USAGE);
  process.exit(positional.length === 0 && !flags.help ? 1 : 0);
}

const distDir = (() => {
  if (typeof flags.app === "string" && flags.app) {
    const found = appSlot(flags.app);
    if ("error" in found) die(found.error);
    return found.dir;
  }
  return typeof flags.dist === "string" && flags.dist ? resolve(flags.dist) : DEFAULT_DIST;
})();
const timeoutMs = Number(flags.timeout ?? DEFAULT_TIMEOUT_MS) || DEFAULT_TIMEOUT_MS;

type Handshake = { port: number; pid: number; token: string };

function readHandshake(dir: string): Handshake {
  const path = join(dir, "devtools.json");
  let raw: string;
  try {
    raw = readFileSync(path, "utf8");
  } catch {
    die(
      `no devtools.json at ${path} — is a dev host running with this dist?\n` +
        `  start one:  run \`sk dev\` in the app's folder, then run this from the same folder\n` +
        `  or point at another slot:  --dist <dir>`,
    );
  }
  try {
    const h = JSON.parse(raw) as Handshake;
    if (!h.port || !h.token) throw new Error("missing port/token");
    return h;
  } catch (e) {
    die(`${path} is not a valid devtools handshake: ${(e as Error).message}`);
  }
}

/** With `held` the connection outlives the reply; `held` settles when the host closes it. */
function send(port: number, payload: string, ms: number, held?: (closed: Promise<void>) => void): Promise<string> {
  return new Promise((resolveReply, reject) => {
    const socket = connect({ host: "127.0.0.1", port });
    let buffer = "";
    const decoder = new StringDecoder("utf8");
    const timer = setTimeout(() => {
      socket.destroy();
      reject(
        new Error(
          `no reply within ${ms}ms — the host's frame pump may be wedged, or the window is ` +
            `mid-drag (gpui runs a modal loop there). Retry, or raise --timeout.`,
        ),
      );
    }, ms);
    const finish = (fn: () => void) => {
      clearTimeout(timer);
      socket.destroy();
      fn();
    };
    socket.on("connect", () => socket.write(payload + "\n"));
    socket.on("data", (chunk) => {
      buffer += decoder.write(chunk);
      const nl = buffer.indexOf("\n");
      if (nl < 0) return;
      if (!held) return finish(() => resolveReply(buffer.slice(0, nl)));
      clearTimeout(timer);
      socket.removeAllListeners("data").resume();
      held(new Promise((closed) => socket.on("close", () => closed())));
      resolveReply(buffer.slice(0, nl));
    });
    socket.on("error", (e) =>
      finish(() =>
        reject(
          new Error(
            `cannot reach 127.0.0.1:${port}: ${e.message} — devtools.json is stale ` +
              `(the host that wrote it exited). Relaunch the host, or --dist another slot.`,
          ),
        ),
      ),
    );
    socket.on("close", () => finish(() => reject(new Error("connection closed before a reply"))));
  });
}

const handshake = readHandshake(distDir);
const windowArg = Number(flags.window);
// `--window` rides on every request; a client that never passes it addresses the primary window.
let request: Record<string, unknown>;
try {
  request = {
    token: handshake.token,
    ...(Number.isFinite(windowArg) ? { window: windowArg } : {}),
    ...buildRequest(positional, flags),
  };
} catch (e) {
  // `commands.ts` throws rather than exiting: the MCP server imports it too.
  if (!(e instanceof UsageError)) throw e;
  die(`${e.message}\n\n${USAGE}`);
}

let closed: Promise<void> | undefined;
const exchange = async (wire: Record<string, unknown>, ms: number): Promise<Reply> => {
  const until = flags.hold === true ? (end: Promise<void>) => void (closed = end) : undefined;
  const line = await send(handshake.port, JSON.stringify(wire), ms, until);
  try {
    return JSON.parse(line) as Reply;
  } catch {
    throw new Error(`the host sent something that is not JSON: ${line.slice(0, 400)}`);
  }
};

let reply: Reply;
try {
  reply =
    request.cmd === "debug"
      ? await follow(request, (wire) => exchange(wire, DEFAULT_TIMEOUT_MS), num(flags.timeout) ?? 60_000)
      : await exchange(request, timeoutMs);
} catch (e) {
  die(String((e as Error).message));
}

// A thrown `eval` is a successful ROUND TRIP carrying `{ok:true, data:{exception}}`; the exit
// code is the shell's error channel, so surface it there too.
const outcome = reply.data as { exception?: string; threw?: boolean } | undefined;
const threw = reply.ok === true && (!!outcome?.exception || outcome?.threw === true);
// The app did what was asked and stopped in the middle of it.
const pending = reply.pending === true;

if (flags.json) {
  console.log(JSON.stringify(reply, null, 2));
} else if (reply.ok) {
  console.log(request.cmd === "debug" ? render(reply.data) : JSON.stringify(reply.data, null, 2));
} else if (pending) {
  console.log(reply.error);
} else {
  console.error(reply.error ?? "unknown error");
}
if (reply.ok && !threw) await closed;
process.exit((reply.ok && !threw) || pending ? 0 : 1);
