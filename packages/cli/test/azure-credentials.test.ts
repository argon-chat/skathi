import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { resolveAzureCredentials } from "../cli/azure-credentials";

const shell = Bun.which("pwsh") ?? (process.platform === "win32" && Bun.which("powershell.exe"));
const direct = { kvu: "url", kvc: "certificate", kvi: "client", kvs: "  test-secret  ", kvt: "tenant" };

test("direct signing preserves the exact secret and reports only the missing field", () => {
  expect(resolveAzureCredentials(direct)).toEqual(direct);
  expect(() => resolveAzureCredentials({ ...direct, kvt: "" })).toThrow("Azure signing requires --kvt or SIGN_KVT.");
  expect(() => resolveAzureCredentials(direct, true)).toThrow("Choose either PowerShell vault");
});

test("the direct mode fills missing options from SIGN_* without replacing explicit options", () => {
  const env = Object.fromEntries(Object.entries(direct).map(([k, v]) => [`SIGN_${k.toUpperCase()}`, v]));
  const child = spawnSync(
    process.execPath,
    [
      "-e",
      `import { resolveAzureCredentials } from "../cli/azure-credentials";
const c = resolveAzureCredentials({ kvi: "override" });
process.exitCode = c.kvi === "override" && c.kvs === "  test-secret  " ? 0 : 1;`,
    ],
    { cwd: import.meta.dir, env: { ...process.env, ...env } },
  );
  expect(child.status).toBe(0);
});

test.skipIf(!shell)(
  "one PowerShell session reads the five vault entries and keeps secrets out of both terminal streams",
  () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-sign-vault-"));
    try {
      const module = "Microsoft.PowerShell.SecretManagement";
      mkdirSync(join(dir, module));
      writeFileSync(
        join(dir, module, `${module}.psm1`),
        `$script:count = 0
function Get-Secret($Name, [switch]$AsPlainText) {
    if (($script:count++) -eq 0) { $Host.UI.WriteLine('Mock vault unlock prompt') }
    if ($Name -eq $env:SK_TEST_MISSING) { throw 'private-test-value' }
    if (-not $AsPlainText) { throw 'expected plaintext' }
    return "private-test-value-$Name-$script:count"
}
`,
      );
      // PowerShell puts the user's own folder first unless the variable already has it.
      const known = spawnSync(
        shell || "pwsh",
        ["-NoProfile", "-Command", "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $env:PSModulePath"],
        { encoding: "utf8" },
      );
      expect(known.status).toBe(0);
      const modules = [dir, known.stdout.trim()].join(delimiter);
      const run = (missing: string) =>
        spawnSync(
          process.execPath,
          [
            "-e",
            `import { resolveAzureCredentials } from "../cli/azure-credentials";
try {
  const c = resolveAzureCredentials({}, true);
  const ok = ["kvu","kvc","kvi","kvs","kvt"].every((f, i) => c[f] === "private-test-value-SIGN_" + f.toUpperCase() + "-" + (i+1));
  process.exitCode = ok ? 0 : 3;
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
              PSModulePath: modules,
              SK_TEST_MISSING: missing,
            },
          },
        );
      const success = run("");
      expect(success.status).toBe(0);
      expect(success.stdout).toBe("");
      expect(success.stderr.trim()).toBe("Mock vault unlock prompt");
      const failure = run("SIGN_KVS");
      expect(failure.status).toBe(1);
      expect(failure.stdout).toBe("");
      expect(failure.stderr).toContain("could not read SIGN_KVS");
      expect(failure.stderr).not.toContain("private-test-value");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  30_000,
);
