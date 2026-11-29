import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { allowsCodeSigning } from "../cli/signing-certificate";

test.skipIf(!Bun.which("openssl"))("code signing requires both Key Usage and Extended Key Usage to permit it", () => {
  const dir = mkdtempSync(join(tmpdir(), "sk-certificate-usage-"));
  try {
    const openssl = (args: string[]) => execFileSync("openssl", args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
    openssl(["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", "signer.key"]);
    for (const [allowed, extensions] of [
      [true, []],
      [true, ["keyUsage=critical,digitalSignature"]],
      [true, ["extendedKeyUsage=codeSigning", "keyUsage=digitalSignature,keyEncipherment"]],
      [false, ["keyUsage=critical,keyCertSign,cRLSign"]],
      [false, ["extendedKeyUsage=codeSigning", "keyUsage=keyEncipherment"]],
      [false, ["extendedKeyUsage=serverAuth", "keyUsage=digitalSignature"]],
    ] as const) {
      const pem = openssl([
        "req",
        "-new",
        "-x509",
        "-days",
        "1",
        "-subj",
        "/CN=Usage Test",
        "-key",
        "signer.key",
        ...extensions.flatMap((extension) => ["-addext", extension]),
      ]);
      expect(allowsCodeSigning(new X509Certificate(pem)), extensions.join(", ")).toBe(allowed);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
