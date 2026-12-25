import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { currentPlatform, hostsFor } from "../packages/cli/cli/platform";
import { buildCaller, buildEngine } from "./build-capi";
import { testDotnetDev } from "./test-dotnet-dev";
import { testDotnetPackage } from "./test-dotnet-package";
import { launch } from "../packages/test/src/index";
import { Client } from "../packages/test/specs/_debug-client";

const root = resolve(import.meta.dir, "..");
const fixture = "packages/test/fixtures/capi";
const payload = join(root, fixture, "dist/debug/.sk/app.skpk");
const work = mkdtempSync(join(tmpdir(), "skathi-host-"));
const kit = join(work, "engine");

function checkDefaultFeatures() {
  const { triple } = hostsFor(currentPlatform());
  const args = ["tree", "--locked", "--target", triple, "--depth", "0", "--format", "{f}"];
  const features = execFileSync("cargo", [...args, "-p", "sk-app", "-p", "skathi", "-p", "sk-capi"], {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
  });
  if (features.split(/[,\s]+/).some((feature) => feature === "c_api" || feature === "c_api_dev"))
    throw new Error("Keep C API features out of default host and embedder builds");
}

function build(command: string, ...args: string[]) {
  execFileSync(command, args, { cwd: root, stdio: "inherit", windowsHide: true });
}

function run(exe: string, args: string[], code: number, marker: string) {
  const name = basename(exe);
  const result = spawnSync(exe, args, {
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
  console.log(`${name} ${args[0] === "--sk-host-info" ? args[1] : args[0]} passed`);
}

/** The debugger is in the dev engine only. The host refuses the first pause and closes the app in the second. */
async function testDebugger() {
  const exe = join(kit, "dev", basename(buildCaller(kit, "debugger")));
  copyFileSync(join(kit, basename(exe)), exe);
  const app = await launch({ app: `${fixture}/src/main.ts`, exe, label: "capi-debugger", env: { SK_DEVTOOLS: "" } });
  const client = new Client(app);
  try {
    await client.debug("enable");
    await client.ask("eval", { js: "debugger" });
    if (!(await client.debug("status")).refused) throw new Error("The refused pause was not reported");
    // The answer may be lost with the app.
    void client.ask("eval", { js: "void setTimeout(() => { debugger; })" });
    const end = Date.now() + 30_000;
    while (app.child.exitCode === null && Date.now() < end) await Bun.sleep(25);
    const log = readFileSync(app.hostLog, "utf8");
    if (app.child.exitCode !== 0 || !log.includes("C debugger host returned"))
      throw new Error(`The debugged host exited with ${app.child.exitCode}\n${log}`);
    console.log("debugger passed");
  } finally {
    client.close();
    await app.close();
  }
}

try {
  checkDefaultFeatures();
  buildEngine(kit, false);
  if (process.platform !== "linux") await testDebugger();
  build("bun", "packages/cli/cli/sk.ts", "build", fixture + "-modules", "--payload-only");
  const modules = buildCaller(kit, "modules");
  run(
    modules,
    [join(root, fixture + "-modules", "dist/debug/.sk/app.skpk")],
    process.platform === "darwin" ? 42 : 0,
    "C modules returned",
  );
  if (process.platform !== "darwin") {
    build("bun", "packages/cli/cli/sk.ts", "build", fixture, "--payload-only");
    const host = buildCaller(kit, "host");
    for (const mode of ["close", "early", "quit", "fail"])
      run(host, ["--sk-host-info", mode, payload], 0, "C host returned");
  }
  if (process.platform === "win32") {
    run(buildCaller(kit, "render"), [payload], 0, "C surface host returned");
    build("dotnet", "run", "--project", "dotnet/tests/Generators");
    const generated = "dotnet/tests/Hosting/app";
    build("bun", "packages/cli/cli/sk.ts", "build", generated, "--payload-only");
    build("bun", "packages/cli/cli/sk.ts", "build", fixture + "-managed", "--payload-only");
    build("bun", "packages/cli/cli/sk.ts", "build", fixture + "-context", "--payload-only");
    for (const project of ["dotnet/tests/Hosting", "dotnet/samples/Hello"])
      build("dotnet", "build", project, "--output", work, `-p:SkathiEngineDir=${kit}`);
    const managed = join(work, "Hosting.exe");
    const types = join(work, "Hosting.skathi.d.ts");
    if (readFileSync(types, "utf8").includes("native:unregistered"))
      throw new Error("Unregistered module leaked into the host's TypeScript declarations");
    copyFileSync(types, join(root, generated, "dist/native-modules.d.ts"));
    build("bun", "node_modules/typescript/bin/tsc", "-p", generated);
    run(managed, ["generated", join(root, generated, "dist/debug/.sk/app.skpk")], 0, "Generated host returned");
    run(managed, ["modules", join(root, fixture + "-managed", "dist/debug/.sk/app.skpk")], 0, "Managed host returned");
    const context = join(root, fixture + "-context", "dist/debug/.sk/app.skpk");
    run(managed, ["context", context], 0, "Context host returned");
    for (const mode of ["contracts", "stop", "fail", "invalid", "cancel", "primary", "dispose"])
      run(managed, [mode, payload], 0, "Managed host returned");
    run(managed, ["quit", payload, "", "я".repeat(1024), "quit", "привет"], 0, "Managed host returned");
    run(join(work, "Hello.exe"), [payload, "quit", "привет"], 42, "Storage directory");
    const native = join(work, "native");
    build(
      "dotnet",
      "publish",
      "dotnet/tests/Hosting",
      "-c",
      "Release",
      "-r",
      "win-x64",
      "-o",
      native,
      "-p:PublishAot=true",
      "-p:IlcOptimizationPreference=Size",
      `-p:SkathiEngineDir=${kit}`,
    );
    const aot = join(native, "Hosting.exe");
    await testDotnetDev(kit, aot);
    run(aot, ["generated", join(root, generated, "dist/debug/.sk/app.skpk")], 0, "Generated host returned");
    run(aot, ["modules", join(root, fixture + "-managed", "dist/debug/.sk/app.skpk")], 0, "Managed host returned");
    run(aot, ["context", context], 0, "Context host returned");
    const buffers = "dotnet/tests/BufferHost/app";
    build("dotnet", "build", "dotnet/tests/BufferHost", "--output", work, `-p:SkathiEngineDir=${kit}`);
    build("bun", "packages/cli/cli/sk.ts", "build", buffers, "--payload-only");
    copyFileSync(join(work, "BufferHost.skathi.d.ts"), join(root, buffers, "dist/native-modules.d.ts"));
    build("bun", "node_modules/typescript/bin/tsc", "-p", buffers);
    run(join(work, "BufferHost.exe"), [join(root, buffers, "dist/debug/.sk/app.skpk")], 0, "Buffer host returned");
    const js = "dotnet/tests/JavaScript";
    build("bun", "packages/cli/cli/sk.ts", "build", js + "/app", "--payload-only");
    const jsPayload = join(root, js, "app/dist/debug/.sk/app.skpk");
    for (const mode of ["jit", "aot"]) {
      const output = join(work, "js-" + mode);
      const args =
        mode === "jit"
          ? ["build", js]
          : [
              "publish",
              js,
              "-c",
              "Release",
              "-r",
              "win-x64",
              "-p:PublishAot=true",
              "-p:IlcOptimizationPreference=Size",
            ];
      build("dotnet", ...args, "--output", output, `-p:SkathiEngineDir=${kit}`);
      if (mode === "jit") {
        copyFileSync(join(output, "JavaScript.skathi.d.ts"), join(root, js, "app/dist/native-modules.d.ts"));
        build("bun", "node_modules/typescript/bin/tsc", "-p", js + "/app");
      }
      run(join(output, "JavaScript.exe"), [jsPayload], 0, "Live JavaScript bindings passed");
    }
  }
  if (process.env.SK_TEST_DOTNET_PACKAGE === "1") await testDotnetPackage(kit);
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 3 });
}
