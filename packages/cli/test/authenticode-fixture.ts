import { execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { appendFileSync, copyFileSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { stripSignature } from "../cli/stamp";

export function powershell(script: string, env: Record<string, string>): string {
  return execFileSync(
    Bun.which("pwsh") ?? "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference = 'Stop'\n" + script],
    { env: { ...process.env, ...env }, encoding: "utf8" },
  ).trim();
}

export function signatureThumbprints(path: string): string[] {
  return powershell(
    "$s = Get-AuthenticodeSignature -LiteralPath $env:SK_TEST_SIGNED_FILE; if ($s.Status -eq 'HashMismatch') { throw $s.StatusMessage }; $s.SignerCertificate.Thumbprint; $s.TimeStamperCertificate.Thumbprint",
    { SK_TEST_SIGNED_FILE: path },
  ).split(/\s+/);
}

export function copyPe(source: string, path: string): void {
  copyFileSync(join(process.env.SystemRoot!, "System32", source), path);
  stripSignature(path);
  // Change the catalog hash so Windows verifies the embedded signature.
  appendFileSync(path, "Skathi signing test");
}

export function signingFixture(dir: string) {
  const openssl = (args: string[], env?: Record<string, string>) =>
    execFileSync("openssl", args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, ...env } });
  for (const [name, subject, usage] of [
    ["signer", "Skathi Test", "codeSigning"],
    ["tsa", "Test Timestamp", "timeStamping"],
  ] as const) {
    openssl([
      "req",
      "-new",
      "-x509",
      "-days",
      "2",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-subj",
      `/CN=${subject}`,
      "-addext",
      "basicConstraints=critical,CA:FALSE",
      "-addext",
      "keyUsage=critical,digitalSignature",
      "-addext",
      `extendedKeyUsage=critical,${usage}`,
      "-keyout",
      `${name}.key`,
      "-out",
      `${name}.pem`,
    ]);
  }
  const certificate = new X509Certificate(readFileSync(join(dir, "signer.pem")));
  const tsa = new X509Certificate(readFileSync(join(dir, "tsa.pem")));
  writeFileSync(
    join(dir, "ts.conf"),
    [
      "[tsa]",
      "default_tsa=local",
      "[local]",
      "serial=ts.serial",
      "signer_cert=tsa.pem",
      "signer_key=tsa.key",
      "signer_digest=sha256",
      "default_policy=1.2.3.4.1",
      "digests=sha256",
    ].join("\n"),
  );
  writeFileSync(join(dir, "ts.serial"), "01\n");
  return {
    certificate,
    thumbprints: [certificate, tsa].map((cert) => cert.fingerprint.replaceAll(":", "")),
    async timestamp(request: Request): Promise<Response> {
      writeFileSync(join(dir, "request.tsq"), Buffer.from(await request.arrayBuffer()));
      const reply = openssl(["ts", "-reply", "-config", "ts.conf", "-queryfile", "request.tsq"]);
      return new Response(reply, { headers: { "Content-Type": "application/timestamp-reply" } });
    },
    writePfx(path: string, password: string): void {
      openssl(
        ["pkcs12", "-export", "-in", "signer.pem", "-inkey", "signer.key", "-out", path, "-passout", "env:SK_TEST_PFX"],
        { SK_TEST_PFX: password },
      );
    },
  };
}
