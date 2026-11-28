import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { localAuthenticodeSigner } from "../cli/local-authenticode";
import { copyPe, signatureThumbprints, signingFixture } from "./authenticode-fixture";

test.skipIf(process.platform !== "win32" || !Bun.which("openssl"))(
  "PFX selection requires the private key of a code-signing certificate",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-local-certificate-"));
    try {
      signingFixture(dir);
      const exe = join(dir, "test.exe");
      copyPe("whoami.exe", exe);
      const original = readFileSync(exe);
      for (const identity of [
        ["-in", "signer.pem", "-nokeys"],
        ["-in", "tsa.pem", "-inkey", "tsa.key"],
      ]) {
        const file = join(dir, "test.pfx");
        execFileSync("openssl", ["pkcs12", "-export", ...identity, "-out", file, "-passout", "pass:"], {
          cwd: dir,
          stdio: "ignore",
        });
        const sign = localAuthenticodeSigner({ provider: "pfx", file }, "");
        await expect(sign(exe)).rejects.toThrow("code-signing certificate and its private key");
        expect(readFileSync(exe)).toEqual(original);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);

test.skipIf(process.platform !== "win32" || !Bun.which("openssl"))(
  "a passwordless PFX signs the PE and a wrong password preserves the preceding signature",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-local-password-"));
    try {
      const fixture = signingFixture(dir);
      const file = join(dir, "identity.pfx");
      const exe = join(dir, "test.exe");
      copyPe("whoami.exe", exe);
      fixture.writePfx(file, "");
      await localAuthenticodeSigner({ provider: "pfx", file }, "")(exe);
      expect(signatureThumbprints(exe)[0]).toBe(fixture.thumbprints[0]);
      const signed = readFileSync(exe);
      fixture.writePfx(file, "test password");
      const wrong = localAuthenticodeSigner({ provider: "pfx", file, password: "incorrect" }, "");
      await expect(wrong(exe)).rejects.toThrow("Check the file and its password");
      expect(readFileSync(exe)).toEqual(signed);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
