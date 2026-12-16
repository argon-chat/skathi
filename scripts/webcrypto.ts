import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { execFileSync } from "node:child_process";

const target = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)/m)?.[1];
if (!target) throw new Error("Cannot determine the Rust host triple");
const result = execFileSync(
  "cargo",
  ["run", "--locked", "--target", target, "-p", "sk-runtime", "--example", "webcrypto"],
  { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
);
const output = join(import.meta.dir, "../packages/cli/check/webcrypto.json");
const data = JSON.stringify(JSON.parse(result), null, 2) + "\n";
if (process.argv.includes("--check")) {
  if (readFileSync(output, "utf8").replaceAll("\r\n", "\n") !== data)
    throw new Error("Web Crypto support has changed. Run bun run webcrypto.");
} else writeFileSync(output, data);
