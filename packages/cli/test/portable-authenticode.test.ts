import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";

test("Jsign receives a token reference, replaces the staged signature and preserves the input on failure", () => {
  const dir = mkdtempSync(join(tmpdir(), "sk-jsign-"));
  try {
    const entry = join(dir, "mock.cjs");
    writeFileSync(
      entry,
      `const fs = require("node:fs");
const args = process.argv.slice(2);
const expected = [
  "--storetype", "AZUREKEYVAULT", "--keystore", "https://example.vault.azure.net",
  "--storepass", "env:SK_JSIGN_ACCESS_TOKEN", "--alias", "certificate", "--alg", "SHA-256",
  "--tsaurl", "https://tsa.example", "--tsmode", "RFC3161", "--replace", "artifact.exe"
];
if (JSON.stringify(args) !== JSON.stringify(expected) || process.env.SK_JSIGN_ACCESS_TOKEN !== "test-token"
    || process.env.SIGN_KVS || process.env.AZURE_CLIENT_SECRET) process.exit(9);
fs.appendFileSync(args.at(-1), "signed");
if (process.env.SK_TEST_FAIL) {
  console.error("upstream-private-value", process.env.SK_JSIGN_ACCESS_TOKEN);
  process.exit(42);
}`,
    );
    if (process.platform === "win32") {
      writeFileSync(join(dir, "jsign.cmd"), `@echo off\r\n"${process.execPath}" "%~dp0mock.cjs" %*\r\n`);
    } else {
      writeFileSync(join(dir, "jsign"), '#!/bin/sh\nexec "$SK_TEST_BUN" "$(dirname "$0")/mock.cjs" "$@"\n', {
        mode: 0o755,
      });
    }
    const target = join(dir, "application with spaces.exe");
    const run = (fail: string) =>
      spawnSync(
        process.execPath,
        [
          "-e",
          `import { signWithJsign } from "../cli/portable-authenticode";
try {
  await signWithJsign(process.env.SK_TEST_FILE, "https://example.vault.azure.net/", "certificate", "test-token", "https://tsa.example");
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}`,
        ],
        {
          cwd: import.meta.dir,
          encoding: "utf8",
          env: {
            ...process.env,
            PATH: dir + delimiter + process.env.PATH,
            SIGN_KVS: "test-secret",
            AZURE_CLIENT_SECRET: "test-secret",
            SK_TEST_BUN: process.execPath,
            SK_TEST_FILE: target,
            SK_TEST_FAIL: fail,
          },
        },
      );
    writeFileSync(target, "original");
    const failed = run("yes");
    expect(failed.status).toBe(1);
    expect(failed.stderr).toContain("exit 42");
    expect(failed.stderr + failed.stdout).not.toMatch(/upstream-private-value|test-token|test-secret/);
    expect(readFileSync(target, "utf8")).toBe("original");
    const success = run("");
    expect(success.status).toBe(0);
    expect(readFileSync(target, "utf8")).toBe("originalsigned");
    expect(readdirSync(dir).some((name) => name.startsWith(".sk-sign-"))).toBe(false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
