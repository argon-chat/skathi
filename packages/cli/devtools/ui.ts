#!/usr/bin/env bun
/**
 * Opens the Skathi inspector on a running app, from a shell.
 *
 *   bun devtools/ui.ts [--target <slot|app>] [--window ID] [--wait]
 *
 * Turns a friendly `--target` into `sk-app.exe --devtools --target <absolute slot>`, which is what
 * F12 spawns. Validate the handshake here so a typo is a message.
 */

import { spawn } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const PKG = resolve(HERE, ".."); // packages/cli
const REPO = resolve(PKG, "../..");
const EXE = join(REPO, "target/x86_64-pc-windows-msvc/debug/sk-app.exe");

const USAGE = `Skathi devtools UI

  bun packages/cli/devtools/ui.ts [options]

Opens the inspector that is embedded in the host binary — the same one F12
opens, launched the same way (\`sk-app --devtools --target <slot>\`).

options
  --target <slot>   the dist slot of the app to inspect: a path, a slot name
                    beside packages/cli (dist, dist-elements, …), or an
                    app name (hello -> dist, elements -> dist-elements).
                    Default: dist
  --window ID       the app window to inspect (see sk ctl windows)
  --wait            stay in the foreground and forward the host's output
  --exe <path>      a different sk-app.exe
`;

function die(message: string): never {
  console.error(message);
  process.exit(1);
}

const argv = process.argv.slice(2);
const flags: Record<string, string | boolean> = {};
for (let i = 0; i < argv.length; i++) {
  const a = argv[i]!;
  if (!a.startsWith("--")) continue;
  const name = a.slice(2);
  if (name === "wait" || name === "help") flags[name] = true;
  else flags[name] = argv[++i] ?? "";
}
if (flags.help) {
  console.log(USAGE);
  process.exit(0);
}

function resolveTargetSlot(spec: string): string {
  if (spec.includes("/") || spec.includes("\\")) return resolve(spec);
  const beside = join(PKG, spec);
  if (existsSync(beside)) return beside;
  const asApp = join(PKG, spec === "hello" ? "dist" : `dist-${spec}`);
  if (existsSync(asApp)) return asApp;
  const slots = readdirSync(PKG).filter((n) => n === "dist" || n.startsWith("dist-"));
  die(
    `no dist slot named ${JSON.stringify(spec)} under ${PKG}\n` +
      `  have: ${slots.join(", ")}\n` +
      `  or pass a path: --target packages/test/.sk-test/slots/hello-123-1`,
  );
}

const targetSlot = resolveTargetSlot(String(flags.target || "dist"));
const handshake = join(targetSlot, "devtools.json");
if (existsSync(handshake)) {
  try {
    const h = JSON.parse(readFileSync(handshake, "utf8"));
    console.log(`[devtools:ui] target ${targetSlot} — port ${h.port}, pid ${h.pid}`);
  } catch {
    console.warn(`[devtools:ui] ${handshake} is not a valid handshake — attaching anyway`);
  }
} else {
  console.warn(
    `[devtools:ui] no devtools.json in ${targetSlot} yet — start the app and the inspector will ` +
      `pick it up (it rescans every few seconds)`,
  );
}

const exe = typeof flags.exe === "string" && flags.exe ? resolve(flags.exe) : EXE;
if (!existsSync(exe)) {
  die(
    `${exe} is missing — build the host first:\n  cargo build -p sk-app\n` +
      `(every build has the inspector; only \`--features no-devtools\` has none)`,
  );
}

const env: Record<string, string> = { ...(process.env as Record<string, string>) };
// SK_DIST names the slot a host serves; an inspector gets a private slot under %TEMP%, so an
// inherited SK_DIST would put its handshake on top of some app's: drop it.
delete env.SK_DIST;

const args = ["--devtools", "--target", targetSlot];
if (typeof flags.window === "string" && flags.window) args.push("--window", flags.window);
console.log(`[devtools:ui] ${exe} ${args.join(" ")}`);
const child = spawn(exe, args, {
  env,
  windowsHide: true,
  stdio: flags.wait ? ["ignore", "pipe", "pipe"] : "ignore",
  detached: !flags.wait && process.platform !== "win32",
});
if (flags.wait) {
  child.stdout?.pipe(process.stdout);
  child.stderr?.pipe(process.stderr);
  child.on("close", (code) => {
    process.exitCode = code ?? 1;
  });
} else {
  child.unref();
  console.log(`[devtools:ui] pid ${child.pid} — it keeps running after this script exits`);
}
