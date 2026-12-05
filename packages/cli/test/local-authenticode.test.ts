import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { localAuthenticodeSigner } from "../cli/local-authenticode";
import { readPe } from "../cli/pe";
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

test.skipIf(process.platform !== "win32" || !Bun.which("openssl"))(
  "a file that is already signed keeps that signature and gets ours beside it",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-local-append-"));
    try {
      const exe = join(dir, "vendor.dll");
      copyPe("whoami.exe", exe);
      const [vendor, ours] = ["vendor", "ours"].map((name) => {
        mkdirSync(join(dir, name));
        const fixture = signingFixture(join(dir, name));
        fixture.writePfx(join(dir, name, "identity.pfx"), "");
        return {
          fixture,
          sign: localAuthenticodeSigner({ provider: "pfx", file: join(dir, name, "identity.pfx") }, ""),
        };
      });
      await vendor!.sign(exe);
      await ours!.sign(exe);
      signatureThumbprints(exe);
      const { offset, size } = readPe(exe).security;
      const table = readFileSync(exe).subarray(offset, offset + size);
      // The first signature stays the file's own; ours is its nested signature attribute.
      const first = table.indexOf(vendor!.fixture.certificate.raw);
      const nested = table.indexOf(Buffer.from("060a2b060104018237020401", "hex"));
      expect(first).toBeGreaterThan(0);
      expect(nested).toBeGreaterThan(first);
      expect(table.indexOf(ours!.fixture.certificate.raw)).toBeGreaterThan(nested);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
