import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { currentPlatform, hostsFor, repoHostExe, type Platform } from "../packages/cli/cli/platform";

const root = resolve(import.meta.dir, "..");
const platform = currentPlatform();
const windows = platform === "windows";
const extension = { windows: "dll", macos: "dylib", linux: "so" }[platform];
const library = `libskathi_0.${extension}`;
const run = { cwd: root, stdio: "inherit", windowsHide: true } as const;

export const engineArchive = (os: Platform, arch: string) => `sk-capi-${os}-${arch}.tar.gz`;
export const capiHeaders = () =>
  readdirSync(join(root, "crates/sk-capi/include")).filter((file) => /^skathi(?:_\w+)?\.h$/.test(file));

function linkOptions(release: boolean): string[] {
  switch (platform) {
    case "windows":
      // JSC distinguishes constructors by address. Folding identical functions breaks that test.
      return ["-C", "link-arg=/OPT:NOICF", ...(release && !process.env.SK_PDB ? ["-C", "link-arg=/DEBUG:NONE"] : [])];
    case "macos":
      return ["-ObjC", "-rpath,/usr/lib/swift", "-no_deduplicate", `-install_name,@rpath/${library}`].flatMap((arg) => [
        "-C",
        "link-arg=-Wl," + arg,
      ]);
    case "linux": {
      const dir = execFileSync("bash", ["scripts/capi/linux-pic.sh"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "inherit"],
      }).trim();
      return ["-L", "native=" + dir, "-C", `link-arg=-Wl,-soname,${library},-z,defs`];
    }
  }
}

function buildLibrary(out: string, release: boolean, feature: "c_api" | "c_api_dev") {
  const hosts = hostsFor(platform);
  const args = [
    "rustc",
    "--locked",
    "--target",
    hosts.triple,
    "-p",
    "sk-capi",
    "--lib",
    "--features",
    feature,
    "--crate-type=cdylib",
  ];
  if (release) args.push("--release");
  const start = performance.now();
  execFileSync("cargo", [...args, "--", ...linkOptions(release)], run);

  const dir = dirname(repoHostExe(root, hosts, release ? "release" : "debug"));
  mkdirSync(out, { recursive: true });
  // Rust adds a lib prefix to Unix shared libraries. The SONAME and install name use the public filename.
  const output = join(out, library);
  copyFileSync(join(dir, windows ? library : "lib" + library), output);
  console.log(
    `Skathi ${feature} built in ${Math.round(performance.now() - start)} ms, library ${statSync(output).size} bytes`,
  );
  if (feature === "c_api_dev") return;
  for (const header of capiHeaders()) copyFileSync(join(root, "crates/sk-capi/include", header), join(out, header));
  if (windows) {
    copyFileSync(join(dir, "libskathi_0.dll.lib"), join(out, "libskathi_0.lib"));
    copyFileSync(
      join(root, "vendor/gpui/crates/gpui/resources/windows/gpui.manifest.xml"),
      join(out, "gpui.manifest.xml"),
    );
  }
}

export function buildEngine(out: string, release: boolean) {
  buildLibrary(join(out, "dev"), release, "c_api_dev");
  buildLibrary(out, release, "c_api");
  console.log(`Skathi production and dev engines and C headers in ${out}`);
}

export function buildCaller(kit: string, name: "host" | "modules" | "render" | "debugger"): string {
  const exe = join(kit, name + (windows ? ".exe" : ""));
  const link = windows
    ? [
        join(kit, "libskathi_0.lib"),
        "-Xlinker",
        "/MANIFEST:EMBED",
        "-Xlinker",
        "/MANIFESTINPUT:" + join(kit, "gpui.manifest.xml"),
      ]
    : ["-L" + kit, "-lskathi_0", "-Wl,-rpath," + (platform === "macos" ? "@loader_path" : "$ORIGIN")];
  execFileSync(
    process.env.CC ?? "clang",
    ["-std=c11", "-Wall", "-Wextra", "-Werror", "-I" + kit, `crates/sk-capi/tests/${name}.c`, ...link, "-o", exe],
    run,
  );
  return exe;
}

export function packageEngine(out: string) {
  const kit = mkdtempSync(join(tmpdir(), "skathi-capi-"));
  try {
    buildEngine(kit, true);
    execFileSync(buildCaller(kit, "modules"), ["--check"], run);
    const files = [library, ...capiHeaders(), `dev/${library}`];
    if (windows) files.push("libskathi_0.lib", "gpui.manifest.xml");
    const archive = engineArchive(platform, process.arch);
    mkdirSync(out, { recursive: true });
    execFileSync("tar", ["-czf", resolve(out, archive), "-C", kit, ...files], run);
    console.log(`[release] ${archive}`);
  } finally {
    rmSync(kit, { recursive: true, force: true, maxRetries: 3 });
  }
}

if (import.meta.main) {
  const { values } = parseArgs({
    options: { release: { type: "boolean" }, out: { type: "string" }, package: { type: "boolean" } },
  });
  const dir = values.out ? resolve(values.out) : join(root, "dist");
  if (values.package) packageEngine(dir);
  else
    buildEngine(
      values.out ? dir : join(dir, `skathi-${windows ? "win" : platform}-${process.arch}`),
      values.release ?? false,
    );
}
