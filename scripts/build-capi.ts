import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

const root = resolve(import.meta.dir, "..");
const target = "x86_64-pc-windows-msvc";

export function buildEngine(out: string, release: boolean) {
  const args = ["build", "--locked", "--target", target, "-p", "sk-capi"];
  if (release) args.push("--release");
  const result = spawnSync("cargo", args, { cwd: root, stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`cargo ${args.join(" ")} failed (${result.status})`);

  const dir = resolve(root, process.env.CARGO_TARGET_DIR ?? "target", target, release ? "release" : "debug");
  mkdirSync(out, { recursive: true });
  copyFileSync(join(dir, "libskathi_0.dll"), join(out, "libskathi_0.dll"));
  copyFileSync(join(dir, "libskathi_0.dll.lib"), join(out, "libskathi_0.lib"));
  copyFileSync(join(root, "crates/sk-capi/include/skathi.h"), join(out, "skathi.h"));
  copyFileSync(
    join(root, "vendor/gpui/crates/gpui/resources/windows/gpui.manifest.xml"),
    join(out, "gpui.manifest.xml"),
  );
  console.log(`Skathi engine and C header in ${out}`);
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { release: { type: "boolean" }, out: { type: "string" } } });
  buildEngine(values.out ? resolve(values.out) : join(root, "dist/skathi-win-x64"), values.release ?? false);
}
