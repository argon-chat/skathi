import { execFileSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { CLI_VERSION } from "../packages/cli/cli/host";
import { currentPlatform } from "../packages/cli/cli/platform";
import { engineArchive } from "./build-capi";

const root = resolve(import.meta.dir, "..");
const platform = currentPlatform();
const os = { windows: "win", linux: "linux", macos: "osx" }[platform];
export const rid = `${os}-${process.arch}`;
export const defaultKit = join(root, "dist", `skathi-${rid.replace("osx-", "macos-")}`);
export const library = `libskathi_0.${{ windows: "dll", macos: "dylib", linux: "so" }[platform]}`;

export function packDotnet(kit: string, feed: string, includeSdk = true) {
  const supported = ["win-x64", "linux-x64", "linux-arm64", "osx-arm64"];
  if (!supported.includes(rid))
    throw new Error(
      `Skathi has no desktop engine for ${rid}. Run packaging on a supported host (${supported.join(", ")}).`,
    );
  const files = [library, join("dev", library)];
  if (platform === "windows") files.push("gpui.manifest.xml");
  for (const file of files) {
    if (!existsSync(join(kit, file))) throw new Error(`Missing ${file}. Use a complete Skathi ${rid} engine kit.`);
  }

  const run = (...args: string[]) => execFileSync("dotnet", args, { cwd: root, stdio: "inherit", windowsHide: true });
  // Common Controls 6 must already be active when loading the Windows library.
  const probeDir = mkdtempSync(join(tmpdir(), "skathi-probe-"));
  try {
    const manifest = platform === "windows" ? [`-p:ApplicationManifest=${resolve(kit, "gpui.manifest.xml")}`] : [];
    run(
      "build",
      "dotnet/Skathi.Metadata",
      "-c",
      "Release",
      "-o",
      probeDir,
      "--artifacts-path",
      join(probeDir, "build"),
      "-p:UseAppHost=true",
      ...manifest,
    );
    const probe = join(probeDir, platform === "windows" ? "Skathi.Metadata.exe" : "Skathi.Metadata");
    for (const mode of ["prod", "dev"]) {
      execFileSync(probe, ["--check-engine", resolve(kit, mode === "dev" ? "dev" : "", library), CLI_VERSION, mode], {
        cwd: root,
        stdio: "inherit",
        windowsHide: true,
      });
    }
    mkdirSync(feed, { recursive: true });
    const options = [
      "-c",
      "Release",
      "-o",
      resolve(feed),
      "--artifacts-path",
      join(probeDir, "pack"),
      `-p:Version=${CLI_VERSION}`,
    ];
    // The Windows release job inherits Platform=x64 from MSVC and builds the SDK for all RIDs.
    if (includeSdk) run("pack", "dotnet/Skathi.Hosting", ...options, "-p:SkathiPack=true", "-p:Platform=AnyCPU");
    run(
      "pack",
      "dotnet/Skathi.Runtime",
      ...options,
      `-p:SkathiEngineDir=${resolve(kit)}`,
      `-p:SkathiRid=${rid}`,
      `-p:SkathiLibrary=${library}`,
    );
  } finally {
    rmSync(probeDir, { recursive: true, force: true, maxRetries: 3 });
  }
}

export function buildCounter() {
  const app = join(root, "dotnet/samples/Counter/app");
  execFileSync(process.execPath, ["packages/cli/cli/sk.ts", "build", app, "--payload-only"], {
    cwd: root,
    stdio: "inherit",
    windowsHide: true,
  });
  return join(app, "dist/debug/.sk");
}

function packageCounter(feed: string) {
  const source = join(root, "dotnet/samples/Counter");
  const stage = mkdtempSync(join(tmpdir(), "skathi-counter-"));
  try {
    const app = join(stage, "app");
    const payload = buildCounter();
    cpSync(join(source, "app/src"), join(app, "src"), { recursive: true });
    copyFileSync(join(source, "app/sk.config.json"), join(app, "sk.config.json"));
    copyFileSync(join(source, "Program.cs"), join(stage, "Program.cs"));
    copyFileSync(join(payload, "app.skpk"), join(stage, "app.skpk"));
    const project = readFileSync(join(source, "Counter.csproj"), "utf8");
    writeFileSync(
      join(stage, "Counter.csproj"),
      project.replace("<PropertyGroup>", `<PropertyGroup>\n    <SkathiVersion>${CLI_VERSION}</SkathiVersion>`),
    );
    const vue = (
      JSON.parse(readFileSync(join(root, "packages/cli/package.json"), "utf8")) as { devDependencies: { vue: string } }
    ).devDependencies.vue;
    writeFileSync(
      join(app, "package.json"),
      JSON.stringify(
        {
          private: true,
          type: "module",
          dependencies: { "@skathi-native/runtime": CLI_VERSION, vue },
          devDependencies: { "@skathi-native/cli": CLI_VERSION },
        },
        null,
        2,
      ),
    );
    execFileSync("tar", [
      "-czf",
      join(feed, `skathi-dotnet-counter-${CLI_VERSION}.tar.gz`),
      "-C",
      stage,
      "Counter.csproj",
      "Program.cs",
      "app.skpk",
      "app",
    ]);
  } finally {
    rmSync(stage, { recursive: true, force: true, maxRetries: 3 });
  }
}

if (import.meta.main) {
  const { values } = parseArgs({
    options: { kit: { type: "string" }, out: { type: "string" }, release: { type: "boolean" } },
  });
  const feed = resolve(values.out ?? "dist/nuget");
  if (values.release) {
    const kit = mkdtempSync(join(tmpdir(), "skathi-release-"));
    try {
      execFileSync("tar", ["-xzf", join(feed, engineArchive(platform, process.arch)), "-C", kit]);
      packDotnet(kit, feed, platform === "windows");
      if (platform === "windows") packageCounter(feed);
    } finally {
      rmSync(kit, { recursive: true, force: true, maxRetries: 3 });
    }
  } else {
    packDotnet(resolve(values.kit ?? defaultKit), feed);
  }
}
