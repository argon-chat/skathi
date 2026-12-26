// The prebuilt Rust kit crates/skathi-prebuilt links: every rlib and proc macro of the `skathi` crate and the native
// libraries they need, so an embedder compiles only its own code.
//
//   bun scripts/build-rust-kit.ts [--out <dir>]        (default: dist/skathi-rust-<triple>)
//
// <out>/deps      rlibs and proc macros, found by hash
// <out>/prod,dev  the `skathi` crate with and without the `prod` feature (dev has the debugger)
// <out>/shared    the crates skathi-prebuilt/patch re-exports
// <out>/native    static and import libraries
// <out>/kit.json  the rustc the kit needs and the linker arguments of the final executable
//
// rustc loads rlibs of its own exact version only. Cargo gives an embedder's crates.io crates the same crate ids as
// the kit's, which rustc refuses to link together, hence the `-C metadata` of the kit's own.

import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { currentPlatform, hostsFor } from "../packages/cli/cli/platform";
import { stripCodeView } from "../vendor/redjs/scripts/strip-codeview";

const ROOT = resolve(import.meta.dir, "..");
const platform = currentPlatform();
const triple = hostsFor(platform).triple;

// As sk-capi's: what needs a grant of the host is in, `sqlite` stays opt-in.
const FEATURES = [
  "audio,spatial-audio,storages,clipboard,indexeddb,webgpu,types,lottie,video,hotkeys,gamepad,webview,tray",
  "notifications,dialogs,share,webauthn,media-session,capture,network,badge,power",
  "ffi,process,fs,serial,hid,usb,sockets",
].join(",");
const SHARED = new Set(["serde", "serde_core", "serde_json"]);
const VARIANTS = { prod: `${FEATURES},prod`, dev: `${FEATURES},debugger` };

interface Package {
  name: string;
  version: string;
}

interface Message {
  reason: string;
  target?: { name: string; kind: string[] };
  features?: string[];
  filenames?: string[];
  linked_paths?: string[];
  out_dir?: string;
  package_id?: string;
}

function build(features: string): Message[] {
  const proc = Bun.spawnSync(
    [
      "cargo",
      "build",
      "--locked",
      "--release",
      "--package=skathi",
      `--target=${triple}`,
      "--no-default-features",
      `--features=${features}`,
      "--config=profile.release.lto=false",
      `--config=target.${triple}.rustflags=["-C","metadata=skathi-kit"]`,
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: ROOT,
      env: { ...process.env, CARGO_TARGET_DIR: join(ROOT, "target", "rust-kit") },
      stdio: ["ignore", "pipe", "inherit"],
      maxBuffer: 2 ** 30,
    },
  );
  if (proc.exitCode !== 0) throw new Error(`cargo build exited with ${proc.exitCode}`);
  return proc.stdout
    .toString()
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as Message);
}

const rustc = (...args: string[]) => Bun.spawnSync(["rustc", ...args], { cwd: ROOT }).stdout.toString();
const about = rustc("-vV");
const field = (name: string) => new RegExp(`^${name}: (.+)$`, "m").exec(about)?.[1]?.trim() ?? "";
const host = field("host");
const sysroot = rustc("--print", "sysroot").trim();

/** `cargo::metadata=<key>=…` of the package's build script. */
function metadata(messages: Message[], pkg: string, key: string): string {
  const run = messages.find(
    (m) => m.reason === "build-script-executed" && new RegExp(`[/#]${pkg}[@#]`).test(m.package_id ?? ""),
  );
  if (!run?.out_dir) throw new Error(`${pkg} ran no build script`);
  const lines = readFileSync(join(dirname(run.out_dir), "run", "stdout"), "utf8").split(/\r?\n/);
  const prefix = `cargo::metadata=${key}=`;
  return lines.find((line) => line.startsWith(prefix))?.slice(prefix.length) ?? "";
}

/** Nine tenths of JavaScriptCore's libraries is debug information. */
function copyStripped(from: string, to: string): void {
  if (platform === "windows") {
    writeFileSync(to, stripCodeView(readFileSync(from)));
    return;
  }
  const tool = join(sysroot, "lib/rustlib", host, "bin", "rust-objcopy");
  // On Linux the tool loads the toolchain's libLLVM.
  const env = { ...process.env, LD_LIBRARY_PATH: join(sysroot, "lib") };
  if (Bun.spawnSync([tool, "--strip-debug", from, to], { env }).exitCode !== 0) copyFileSync(from, to);
}

const { values } = parseArgs({ options: { out: { type: "string" } } });
const out = resolve(values.out ?? join(ROOT, "dist", `skathi-rust-${triple}`));
if (existsSync(out) && readdirSync(out).length > 0 && !existsSync(join(out, "kit.json")))
  throw new Error(`${out} is not empty and holds no kit. Name another directory in --out.`);

const lock = Bun.TOML.parse(readFileSync(join(ROOT, "Cargo.lock"), "utf8")) as { package: Package[] };
const shims = new Map<string, string[]>();
for (const name of SHARED) {
  const shim = join(ROOT, "crates/skathi-prebuilt/patch", name, "Cargo.toml");
  const manifest = Bun.TOML.parse(readFileSync(shim, "utf8")) as { package: Package; features: object };
  const { version } = manifest.package;
  if (!lock.package.some((p) => p.name === name && p.version === version))
    throw new Error(`${shim} says ${version}, Cargo.lock has another ${name}. Set the version of Cargo.lock.`);
  // `std` implies `alloc`.
  shims.set(
    name,
    Object.keys(manifest.features).filter((feature) => feature !== "default" && feature !== "alloc"),
  );
}

rmSync(out, { recursive: true, force: true });
for (const dir of ["deps", "shared", "native", "resources", ...Object.keys(VARIANTS)])
  mkdirSync(join(out, dir), { recursive: true });
// Marks the directory as a kit's, so that a build that fails can be repeated.
writeFileSync(join(out, "kit.json"), "{}\n");

const native = new Set<string>();
let linkArgs = "";
let resources = "";
for (const [variant, features] of Object.entries(VARIANTS)) {
  const start = performance.now();
  const messages = build(features);
  for (const message of messages) {
    for (const path of message.linked_paths ?? []) native.add(path.replace(/^\w+=/, ""));
    if (message.reason !== "compiler-artifact" || !message.target) continue;
    for (const file of message.filenames ?? []) {
      const rlib = file.endsWith(".rlib") && file.includes(triple);
      const macro = message.target.kind.includes("proc-macro") && /\.(dll|so|dylib)$/.test(file);
      if (!rlib && !macro) continue;
      const { name } = message.target;
      const missing = rlib ? shims.get(name)?.filter((feature) => !message.features?.includes(feature)) : undefined;
      if (missing?.length)
        throw new Error(`The kit's ${name} is compiled without ${missing}. Remove it from the shim.`);
      const dir = name === "skathi" ? variant : SHARED.has(name) ? "shared" : "deps";
      copyFileSync(file, join(out, dir, basename(file)));
    }
  }
  // Folding depends on the linker: the wrapper's build script chooses for the embedder's.
  linkArgs = metadata(messages, "skathi", "link_args")
    .split(" ")
    .filter((arg) => !arg.startsWith("/OPT:"))
    .join(" ");
  resources = metadata(messages, "skathi", "windows_resources");
  console.log(`[rust-kit] ${variant} built in ${Math.round((performance.now() - start) / 1000)} s`);
}

const library = platform === "windows" ? /\.lib$/i : /^lib.+\.a$/;
for (const dir of native) {
  // The toolchain's own libraries come with the embedder's.
  if (/Visual Studio|Windows Kits|^\/usr\//.test(dir) || !existsSync(dir)) continue;
  for (const name of readdirSync(dir)) if (library.test(name)) copyStripped(join(dir, name), join(out, "native", name));
}
if (resources)
  for (const name of readdirSync(resources)) copyFileSync(join(resources, name), join(out, "resources", name));

const { version } = JSON.parse(readFileSync(join(ROOT, "packages/cli/package.json"), "utf8")) as { version: string };
writeFileSync(
  join(out, "kit.json"),
  `${JSON.stringify({ version, target: triple, rustc: `${field("release")} ${field("commit-hash")}`, linkArgs, windowsResources: resources !== "" }, null, 2)}\n`,
);
console.log(`[rust-kit] ${out}`);
