import { expect, test } from "bun:test";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { portablePfxSigner } from "../cli/portable-authenticode";

function addKey(file: string, password: string, alias: string, usage: string, expired = false) {
  execFileSync(
    "keytool",
    [
      "-genkeypair",
      "-keyalg",
      "EC",
      "-dname",
      "CN=Skathi Test",
      "-ext",
      `EKU=${usage}`,
      "-alias",
      alias,
      "-storetype",
      "PKCS12",
      "-keystore",
      file,
      "-storepass:env",
      "SK_TEST_KEYTOOL_PASS",
      ...(expired ? ["-startdate", "-10d", "-validity", "1"] : []),
    ],
    { env: { ...process.env, SK_TEST_KEYTOOL_PASS: password }, stdio: "pipe" },
  );
}

for (const kind of ["azure", "pfx", "prefixed"])
  test.skipIf(kind !== "azure" && !Bun.which("keytool"))(
    `Jsign uses the selected ${kind} identity and preserves input on failure`,
    () => {
      const dir = mkdtempSync(join(tmpdir(), "sk-jsign-"));
      try {
        const store = join(dir, "release key.pfx");
        const password = kind === "prefixed" ? "env:literal-password" : "test-pfx-password";
        if (kind !== "azure") {
          addKey(store, password, "unrelated", "serverAuth");
          addKey(store, password, "release", "codeSigning");
        }
        const entry = join(dir, "mock.cjs");
        writeFileSync(
          entry,
          `const fs = require("node:fs");
const args = process.argv.slice(2);
const pfx = process.env.SK_TEST_KIND !== "azure";
const wrapped = process.env.SK_TEST_KIND === "prefixed";
const store = args[args.indexOf("--keystore") + 1];
if (pfx) fs.writeFileSync(process.env.SK_TEST_SNAPSHOT, store);
const expected = [
  ...(pfx ? ["--storetype", "PKCS12", "--keystore", store, "--alias", wrapped ? "signer" : "release", "--storepass", "env:SK_JSIGN_STORE_PASSWORD"] :
    ["--storetype", "AZUREKEYVAULT", "--keystore", "https://example.vault.azure.net", "--alias", "certificate", "--certfile", "signing-certificate.cer", "--storepass", "env:SK_JSIGN_ACCESS_TOKEN"]),
  "--alg", "SHA-256",
  "--tsaurl", "https://tsa.example", "--tsmode", "RFC3161", "--replace", "artifact.exe"
];
if (JSON.stringify(args) !== JSON.stringify(expected) || (pfx ? !fs.existsSync(store) || require("node:path").dirname(store) === process.cwd() || !!process.env.RELEASE_PASSWORD :
    process.env.SK_JSIGN_ACCESS_TOKEN !== "test-token" || fs.readFileSync("signing-certificate.cer", "utf8") !== "selected Azure DER")
    || process.env.SIGN_KVS || process.env.AZURE_CLIENT_SECRET || process.env.SK_SIGN_PFX_PASSWORD) process.exit(9);
if (pfx && (wrapped ? !/^[0-9a-f]{64}$/.test(process.env.SK_JSIGN_STORE_PASSWORD) : process.env.SK_JSIGN_STORE_PASSWORD !== "test-pfx-password")) process.exit(8);
if (wrapped) require("node:child_process").execFileSync("keytool", ["-list", "-keystore", store, "-storepass:env", "SK_JSIGN_STORE_PASSWORD", "-alias", "signer"], {stdio: "ignore"});
fs.appendFileSync(args.at(-1), "signed");
if (process.env.SK_TEST_FAIL) {
  console.error("upstream-private-value", pfx ? process.env.SK_JSIGN_STORE_PASSWORD : process.env.SK_JSIGN_ACCESS_TOKEN);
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
        const snapshot = join(dir, "snapshot-path");
        const run = (fail: string) =>
          spawnSync(
            process.execPath,
            [
              "-e",
              `import { portablePfxSigner, signWithJsign } from "../cli/portable-authenticode";
try {
  if (process.env.SK_TEST_KIND !== "azure") {
    const sign = await portablePfxSigner(process.env.SK_TEST_PFX, "RELEASE_PASSWORD", process.env.RELEASE_PASSWORD, "https://tsa.example");
    await sign(process.env.SK_TEST_FILE);
  }
  else
    await signWithJsign(process.env.SK_TEST_FILE, "https://example.vault.azure.net/", "certificate", "test-token", "https://tsa.example", Buffer.from("selected Azure DER"));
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
                SK_SIGN_PFX_PASSWORD: "test-unused-secret",
                RELEASE_PASSWORD: password,
                SK_TEST_BUN: process.execPath,
                SK_TEST_FILE: target,
                SK_TEST_KIND: kind,
                SK_TEST_PFX: store,
                SK_TEST_SNAPSHOT: snapshot,
                SK_TEST_FAIL: fail,
              },
            },
          );
        writeFileSync(target, "original");
        const failed = run("yes");
        expect(failed.status, failed.stderr).toBe(1);
        expect(failed.stderr).toContain("exit 42");
        expect(failed.stderr + failed.stdout).not.toMatch(
          /upstream-private-value|test-token|test-secret|test-pfx-password|env:literal-password/,
        );
        expect(readFileSync(target, "utf8")).toBe("original");
        if (kind !== "azure") expect(existsSync(readFileSync(snapshot, "utf8"))).toBe(false);
        const success = run("");
        expect(success.status, success.stderr).toBe(0);
        expect(readFileSync(target, "utf8")).toBe("originalsigned");
        if (kind !== "azure") expect(existsSync(readFileSync(snapshot, "utf8"))).toBe(false);
        expect(readdirSync(dir).some((name) => name.startsWith(".sk-sign-"))).toBe(false);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    },
    90_000,
  );

test.skipIf(!Bun.which("keytool"))(
  "PFX selection rejects unrelated, expired and ambiguous code-signing identities",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-pfx-alias-"));
    try {
      const store = join(dir, "keys.p12");
      const password = "fixture-only";
      const select = () => portablePfxSigner(store, "RELEASE_PASSWORD", password, "https://tsa.example");
      addKey(store, password, "tls", "serverAuth");
      await expect(select()).rejects.toThrow("must contain a code-signing certificate");
      addKey(store, password, "old", "codeSigning", true);
      await expect(select()).rejects.toThrow("expired or not yet valid");
      addKey(store, password, "first", "codeSigning");
      expect(typeof (await select())).toBe("function");
      addKey(store, password, "second", "codeSigning");
      await expect(select()).rejects.toThrow("multiple code-signing keys");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  90_000,
);
