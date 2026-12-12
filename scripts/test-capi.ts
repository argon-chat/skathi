import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { buildEngine } from "./build-capi";

const root = resolve(import.meta.dir, "..");
const fixture = "packages/test/fixtures/capi";
const payload = join(root, fixture, "dist/debug/.sk/app.skpk");
const work = mkdtempSync(join(tmpdir(), "skathi-host-"));
const kit = join(work, "engine");

function build(command: string, ...args: string[]) {
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} ${args.join(" ")} failed (${result.status})`);
}

function run(name: string, args: string[], code: number, marker: string) {
  const result = spawnSync(join(work, name), args, {
    cwd: root,
    env: {
      ...process.env,
      SK_WINDOW_FOCUS: "never",
      SK_DEVTOOLS: "0",
      SK_DATA_DIR: join(work, "profile"),
      SK_SINGLE_INSTANCE: "1",
    },
    encoding: "utf8",
    windowsHide: true,
    timeout: 60_000,
  });
  if (result.error) throw result.error;
  if (result.status !== code || !result.stdout.includes(marker))
    throw new Error(`${name} ${args.join(" ")} exited with ${result.status}\n${result.stderr}\n${result.stdout}`);
  console.log(`${name} ${name === "host.exe" ? args[1] : args[0]} passed`);
}

function buildCaller(name: string) {
  build(
    "clang",
    "-std=c11",
    "-Wall",
    "-Wextra",
    "-Werror",
    "-I" + kit,
    `crates/sk-capi/tests/${name}.c`,
    join(kit, "libskathi_0.lib"),
    "-o",
    join(work, name + ".exe"),
    "-Xlinker",
    "/MANIFEST:EMBED",
    "-Xlinker",
    "/MANIFESTINPUT:" + join(kit, "gpui.manifest.xml"),
  );
}

try {
  buildEngine(kit, false);
  build("bun", "packages/cli/cli/sk.ts", "build", fixture, "--payload-only");
  build("bun", "packages/cli/cli/sk.ts", "build", fixture + "-modules", "--payload-only");
  buildCaller("host");
  buildCaller("modules");
  for (const project of ["dotnet/tests/Hosting", "dotnet/samples/Hello"])
    build("dotnet", "build", project, "--output", work, `-p:SkathiEngineDir=${kit}`);
  for (const mode of ["close", "early", "quit", "fail"])
    run("host.exe", ["--sk-host-info", mode, payload], 0, "C host returned");
  run("modules.exe", [join(root, fixture + "-modules", "dist/debug/.sk/app.skpk")], 0, "C modules returned");
  for (const mode of ["contracts", "stop", "fail", "invalid", "cancel", "primary", "dispose"])
    run("Hosting.exe", [mode, payload], 0, "Managed host returned");
  run("Hosting.exe", ["quit", payload, "", "я".repeat(1024), "quit", "привет"], 0, "Managed host returned");
  run("Hello.exe", [payload, "quit", "привет"], 42, "Storage directory");
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 3 });
}
