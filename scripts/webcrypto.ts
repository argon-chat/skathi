import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { execFileSync, type ExecFileSyncOptionsWithStringEncoding } from "node:child_process";

const { values } = parseArgs({ options: { check: { type: "boolean" }, exe: { type: "string" } } });

/** Runs the example, built already with `--exe`. */
function table(): string {
  const options: ExecFileSyncOptionsWithStringEncoding = { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] };
  if (values.exe) return execFileSync(resolve(values.exe) + (process.platform === "win32" ? ".exe" : ""), options);
  const target = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)/m)?.[1];
  if (!target) throw new Error("Cannot determine the Rust host triple");
  const run = ["run", "--locked", "--target", target, "-p", "sk-runtime", "--example", "webcrypto"];
  return execFileSync("cargo", run, options);
}

const output = join(import.meta.dir, "../packages/cli/check/webcrypto.json");
const data = JSON.stringify(JSON.parse(table()), null, 2) + "\n";
if (values.check) {
  if (readFileSync(output, "utf8").replaceAll("\r\n", "\n") !== data)
    throw new Error("Web Crypto support has changed. Run bun run webcrypto.");
} else writeFileSync(output, data);
