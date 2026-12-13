import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { testJavaScriptPackage } from "../dotnet/tests/JavaScript/package";
import { CLI_VERSION, hostInfo } from "../packages/cli/cli/host";
import { AD_HOC, signBundle, stageDotnetFiles } from "../packages/cli/cli/macos-bundle";
import { buildCounter, defaultKit, library, packDotnet, rid } from "./pack-dotnet";

const root = resolve(import.meta.dir, "..");
const source = join(root, "dotnet/samples/Counter");
const executable = process.platform === "win32" ? "Counter.exe" : "Counter";

function snapshot(project: string) {
  const files = new Map<string, { bytes: number; time: number }>();
  for (const dir of ["bin", "obj"]) {
    const folder = join(project, dir);
    if (!existsSync(folder)) continue;
    for (const file of readdirSync(folder, { recursive: true, withFileTypes: true })) {
      if (!file.isFile()) continue;
      const path = join(file.parentPath, file.name);
      const stat = statSync(path);
      files.set(path, { bytes: stat.size, time: stat.mtimeMs });
    }
  }
  return files;
}

function run(exe: string, work: string, mode: string, code: number, ...markers: string[]) {
  const result = spawnSync(exe, [mode], {
    cwd: work,
    windowsHide: true,
    encoding: "utf8",
    timeout: 60_000,
    env: { ...process.env, SK_WINDOW_FOCUS: "never", SK_DATA_DIR: join(work, "profile"), SK_DEVTOOLS: "0" },
  });
  if (result.error) throw result.error;
  const output = result.stdout + result.stderr;
  if (result.status !== code || markers.some((marker) => output.split(marker).length !== 2))
    throw new Error(
      `${exe} ${mode} returned ${result.status}. Expected ${code} with one of each ${markers.join(", ")}.\n${output}`,
    );
}

function macBundle(output: string, work: string) {
  const bundle = join(work, `Counter-${basename(output)}.app`);
  const contents = join(bundle, "Contents");
  stageDotnetFiles({ source: output, contents, dev: false, codesign: "codesign" });
  const host = join(contents, "MacOS", executable);
  copyFileSync(join(output, executable), host);
  chmodSync(host, 0o755);
  writeFileSync(
    join(contents, "Info.plist"),
    `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.skathi.counter</string>
<key>CFBundleExecutable</key><string>Counter</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>`,
  );
  signBundle("codesign", bundle, AD_HOC, null);
  return host;
}

export async function testDotnetPackage(kit: string) {
  const work = mkdtempSync(join(tmpdir(), "skathi-consumer-"));
  const project = join(work, "Counter");
  const feed = join(work, "feed");
  try {
    packDotnet(kit, feed);
    const payload = buildCounter();
    mkdirSync(project);
    for (const file of ["Counter.csproj", "Program.cs"]) copyFileSync(join(source, file), join(project, file));
    copyFileSync(join(payload, "app.skpk"), join(project, "app.skpk"));
    writeFileSync(
      join(work, "NuGet.Config"),
      `<configuration>
  <packageSources><clear/><add key="feed" value="feed"/><add key="public" value="https://api.nuget.org/v3/index.json"/></packageSources>
  <packageSourceMapping>
    <packageSource key="feed"><package pattern="Skathi.*"/></packageSource>
    <packageSource key="public"><package pattern="*"/></packageSource>
  </packageSourceMapping>
</configuration>`,
    );
    const args = [`-p:SkathiVersion=${CLI_VERSION}`, "--nologo", "--disable-build-servers"];
    const env = { ...process.env, NUGET_PACKAGES: join(work, "packages"), MSBUILDDISABLENODEREUSE: "1" };
    const dotnet = (...command: string[]) =>
      execFileSync("dotnet", [...command, ...args], { cwd: project, env, windowsHide: true, stdio: "inherit" });
    dotnet("restore");
    const bin = join(project, "bin/host");
    const buildArgs = ["build", "--no-restore", "--output", bin];
    const build = (name: string) => {
      const before = snapshot(project);
      const start = performance.now();
      dotnet(...buildArgs);
      const elapsed = Math.round(performance.now() - start);
      let bytes = 0;
      for (const [file, stat] of snapshot(project)) {
        if (before.get(file)?.time !== stat.time) {
          if (before.has(file) && file.endsWith(library)) throw new Error("A managed edit replaced the engine");
          bytes += stat.bytes;
        }
      }
      console.log(`Skathi ${rid} ${name} built in ${elapsed} ms, generated ${bytes} bytes`);
    };
    build("clean");
    const dev = hostInfo(join(bin, executable), { ...env, SK_DOTNET_DEV: "1" });
    if (dev.mode !== "dev" || dev.skathi !== CLI_VERSION) throw new Error("Unexpected packaged dev engine");
    const sourceFile = join(project, "Program.cs");
    const original = readFileSync(sourceFile, "utf8");
    const edited = original.replace("Volatile.Read(ref count)", "Interlocked.CompareExchange(ref count, 0, 0)");
    if (original === edited) throw new Error("Counter handler edit was not applied");
    writeFileSync(sourceFile, edited);
    build("handler edit");
    for (const [property, message] of [
      [`-p:SkathiEngineDir=${join(work, "missing")}`, "Skathi engine missing"],
      ["-p:SkathiRuntimeVersion=0.0.0", "Reference Skathi.Runtime."],
    ] as const) {
      const result = spawnSync("dotnet", [...buildArgs, ...args, property], {
        cwd: project,
        env,
        windowsHide: true,
        encoding: "utf8",
      });
      if (result.status === 0 || !result.stdout.includes(message))
        throw new Error(`Missing diagnostic: ${message}\n${result.stdout}`);
    }
    if (process.platform === "darwin") {
      copyFileSync(join(root, "dotnet/tests/AppKit/Probe.cs"), join(project, "Probe.cs"));
      writeFileSync(
        sourceFile,
        edited.replace("return await builder.Build().RunAsync();", "return Probe.Run(builder, args[0]);"),
      );
    }
    for (const mode of ["jit", "aot"]) {
      const out = join(work, mode);
      const options =
        mode === "jit" ? ["--self-contained", "false"] : ["-p:PublishAot=true", "-p:IlcOptimizationPreference=Size"];
      dotnet("publish", "-c", "Release", "-r", rid, "-o", out, ...options);
      if (existsSync(join(out, "dev", library))) throw new Error("Production publish contains the dev library");
      if (
        !readFileSync(join(out, "Counter.skathi.d.ts"), "utf8").includes(
          "function add(amount: number): Promise<number>",
        )
      )
        throw new Error("NuGet generator did not publish the counter declaration");
      const exe = process.platform === "darwin" ? macBundle(out, work) : join(out, executable);
      if (process.platform === "darwin") {
        const markers = ["VM shutdown", "Managed services stopped", "Counter service stopped"];
        run(exe, work, "--verify", 42, ...markers);
        run(exe, work, "--service", 0, ...markers);
        run(exe, work, "--quit", 0, ...markers);
        run(exe, work, "--shutdown-error", 1, ...markers, "shutdown rejected");
        run(exe, work, "--setup-error", 1, "Aborting setup");
      } else run(exe, work, "--verify", 42, "Counter service stopped");
      console.log(`Skathi ${rid} ${mode} loaded the prebuilt library, called native:counter and shut down`);
    }
    if (process.platform === "win32") await testJavaScriptPackage(work, env);
  } finally {
    rmSync(work, { recursive: true, force: true, maxRetries: 5 });
  }
}

if (import.meta.main) await testDotnetPackage(resolve(process.argv[2] ?? defaultKit));
