import { expect, test } from "bun:test";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { copyPe, powershell, signatureThumbprints, signingFixture } from "./authenticode-fixture";

const windows = process.platform === "win32" && Boolean(Bun.which("openssl"));

async function sk(args: string[], env: Record<string, string> = {}) {
  const cli = join(import.meta.dir, "../cli/sk.ts");
  const child = Bun.spawn([process.execPath, cli, ...args], {
    env: { ...process.env, ...env },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [code, stdout, stderr] = await Promise.all([
    child.exited,
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);
  return { code, stdout, stderr };
}

test.skipIf(!windows)(
  "a config-relative PFX signs an MSIX and its embedded EXE and DLL",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-pfx-"));
    try {
      const fixture = signingFixture(dir);
      const password = randomUUID();
      const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: fixture.timestamp });
      try {
        const env = { SK_SIGN_PFX_PASSWORD: password };
        const timestampUrl = new URL("/timestamp", server.url).href;
        const input = join(dir, "input");
        mkdirSync(input);
        const pfxPath = join(input, "signer.pfx");
        fixture.writePfx(pfxPath, password);
        const exe = join(input, "sample.exe");
        const dll = join(input, "library.dll");
        copyPe("whoami.exe", exe);
        copyPe("version.dll", dll);
        const original = readFileSync(exe);
        const args = [
          "sign",
          "--pfx",
          pfxPath,
          "--pfx-password-env",
          "SK_TEST_PFX",
          "--timestamp-url",
          timestampUrl,
          exe,
        ];
        const incorrectPassword = "incorrect-" + password;
        const bad = await sk(args, { SK_TEST_PFX: incorrectPassword });
        expect(bad.code).not.toBe(0);
        expect(bad.stderr + bad.stdout).not.toContain(incorrectPassword);
        expect(readFileSync(exe)).toEqual(original);
        const conflict = await sk(["sign", "--pfx", pfxPath, "--thumbprint", fixture.thumbprints[0]!, exe]);
        expect(conflict.code).not.toBe(0);
        expect(conflict.stderr).toContain("more than one provider");

        const missing = await sk([
          "sign",
          "--sign",
          "windows-store",
          "--thumbprint",
          fixture.thumbprints[0]!,
          "--timestamp-url",
          timestampUrl,
          exe,
        ]);
        expect(missing.code).not.toBe(0);
        expect(readFileSync(exe)).toEqual(original);

        writeFileSync(join(dir, "main.ts"), "");
        writeFileSync(
          join(dir, "sk.config.json"),
          JSON.stringify({
            name: "sample",
            id: "com.skathi.sample",
            version: "1.0.0",
            windows: { sign: { provider: "pfx", file: "input/signer.pfx", timestampUrl } },
            package: { windows: { formats: ["msix"], msix: { publisher: "CN=Skathi Test" } } },
          }),
        );
        const packageArgs = ["package", dir, "--from", input, "--exe", "sample.exe", "--json"];
        const packaged = await sk(packageArgs, env);
        expect(packaged.code, packaged.stderr).toBe(0);
        const { artifacts } = JSON.parse(packaged.stdout) as { artifacts: { path: string; signed: boolean }[] };
        expect(artifacts).toHaveLength(1);
        const artifact = artifacts[0]!;
        expect(artifact.signed).toBe(true);
        expect(readFileSync(exe)).toEqual(original);
        const unpacked = join(dir, "unpacked");
        powershell(
          "Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory($env:SK_TEST_MSIX, $env:SK_TEST_DEST)",
          { SK_TEST_MSIX: artifact.path, SK_TEST_DEST: unpacked },
        );
        for (const path of [artifact.path, join(unpacked, "sample.exe"), join(unpacked, "library.dll")])
          expect(signatureThumbprints(path)).toEqual(fixture.thumbprints);
        expect(existsSync(join(unpacked, "signer.pfx"))).toBe(false);
        const signed = await sk(args, { SK_TEST_PFX: password });
        expect(signed.code, signed.stderr).toBe(0);
        expect(signatureThumbprints(exe)).toEqual(fixture.thumbprints);
        rmSync(pfxPath);
        const unsigned = await sk([...packageArgs, "--no-sign"]);
        expect(unsigned.code, unsigned.stderr).toBe(0);
        expect(JSON.parse(unsigned.stdout).artifacts[0].signed).toBe(false);
      } finally {
        await server.stop(true);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  30_000,
);

// Opt in on an account where the test may import a temporary private key into CurrentUser\My.
test.skipIf(!windows || process.env.SK_TEST_WINDOWS_CERT_STORE !== "1")(
  "sk sign selects a non-exportable store key by thumbprint",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-store-"));
    try {
      const fixture = signingFixture(dir);
      const pfx = join(dir, "fixture.pfx");
      const password = randomUUID();
      fixture.writePfx(pfx, password);
      const thumbprint = fixture.thumbprints[0]!;
      const imported = powershell(
        "$pass = ConvertTo-SecureString $env:SK_TEST_PFX_PASSWORD -AsPlainText -Force; (Import-PfxCertificate -FilePath $env:SK_TEST_PFX_FILE -CertStoreLocation 'Cert:\\CurrentUser\\My' -Password $pass).Thumbprint",
        { SK_TEST_PFX_FILE: pfx, SK_TEST_PFX_PASSWORD: password },
      );
      try {
        expect(imported).toBe(thumbprint);
        rmSync(pfx);
        const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: fixture.timestamp });
        try {
          const exe = join(dir, "sample.exe");
          copyPe("whoami.exe", exe);
          const result = await sk([
            "sign",
            "--sign",
            "windows-store",
            "--thumbprint",
            thumbprint.toLowerCase(),
            "--store-location",
            "CurrentUser",
            "--timestamp-url",
            server.url.href,
            exe,
          ]);
          expect(result.code, result.stderr).toBe(0);
          expect(signatureThumbprints(exe)).toEqual(fixture.thumbprints);
        } finally {
          await server.stop(true);
        }
      } finally {
        powershell("Remove-Item -LiteralPath ('Cert:\\CurrentUser\\My\\' + $env:SK_TEST_THUMBPRINT) -DeleteKey", {
          SK_TEST_THUMBPRINT: thumbprint,
        });
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  30_000,
);
