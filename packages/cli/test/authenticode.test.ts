import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { constants, privateEncrypt, X509Certificate } from "node:crypto";
import { appendFileSync, copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { signAuthenticode } from "../cli/authenticode";
import { writeAppx } from "../cli/package/appx";

const windows = test.skipIf(process.platform !== "win32" || !Bun.which("openssl"));
const manifest = `<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="Skathi.Test" Publisher="CN=Skathi Test" Version="1.0.0.0" ProcessorArchitecture="neutral"/>
  <Properties><DisplayName>Test</DisplayName><PublisherDisplayName>Test</PublisherDisplayName>
    <Logo>logo.png</Logo><ResourcePackage>true</ResourcePackage></Properties>
  <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.0.0" MaxVersionTested="10.0.26100.0"/></Dependencies>
  <Resources><Resource Language="en-us"/></Resources></Package>`;

windows(
  "sk sign embeds the Key Vault signature and RFC 3161 timestamp in a PE and an MSIX",
  async () => {
    const dir = mkdtempSync(join(tmpdir(), "sk-authenticode-"));
    const openssl = (args: string[]) => execFileSync("openssl", args, { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
    try {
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
      const key = readFileSync(join(dir, "signer.key"));
      const signDigest = async (digest: Buffer) =>
        privateEncrypt(
          { key, padding: constants.RSA_PKCS1_PADDING },
          Buffer.concat([Buffer.from("3031300d060960864801650304020105000420", "hex"), digest]),
        );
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
      let timestampRequests = 0;
      let signatures = 0;
      const vault = "https://sk-test.vault.azure.net";
      const server = Bun.serve({
        hostname: "127.0.0.1",
        port: 0,
        async fetch(request) {
          const { pathname } = new URL(request.url);
          if (pathname === "/test-tenant/oauth2/v2.0/token") {
            const body = new URLSearchParams(await request.text());
            if (body.get("client_secret") !== "test-secret") return new Response(null, { status: 401 });
            return Response.json({ access_token: "test-token", expires_in: 3600 });
          }
          if (pathname !== "/timestamp" && request.headers.get("Authorization") !== "Bearer test-token")
            return new Response(null, { status: 403 });
          if (pathname === "/certificates/test")
            return Response.json({ cer: certificate.raw.toString("base64"), kid: vault + "/keys/test/version" });
          if (pathname === "/keys/test/version/sign") {
            const body = (await request.json()) as { value: string; alg: string };
            const digest = Buffer.from(body.value, "base64url");
            if (digest.length !== 32 || body.alg !== "RS256") return new Response(null, { status: 400 });
            signatures++;
            const signed = await signDigest(digest);
            return Response.json({ value: signed.toString("base64url") });
          }
          if (pathname !== "/timestamp") return new Response(null, { status: 404 });
          writeFileSync(join(dir, "request.tsq"), Buffer.from(await request.arrayBuffer()));
          const reply = openssl(["ts", "-reply", "-config", "ts.conf", "-queryfile", "request.tsq"]);
          timestampRequests++;
          return new Response(reply, { headers: { "Content-Type": "application/timestamp-reply" } });
        },
      });
      try {
        const exe = join(dir, "sample.exe");
        copyFileSync(join(process.env.SystemRoot!, "System32", "whoami.exe"), exe);
        // Change the catalog hash so PowerShell verifies our embedded signature.
        appendFileSync(exe, "Skathi signing test");
        const msix = join(dir, "sample.msix");
        writeAppx(msix, ["logo.png"], () => Buffer.from("test"), manifest);
        const preload = join(dir, "mock-azure.js");
        writeFileSync(
          preload,
          `const http = fetch;
          globalThis.fetch = (url, init) => http(new URL(new URL(url).pathname, ${JSON.stringify(server.url.href)}), init);`,
        );
        const cli = fileURLToPath(new URL("../cli/sk.ts", import.meta.url));
        const child = Bun.spawn(
          [
            process.execPath,
            "--preload",
            preload,
            cli,
            "sign",
            "--kvu",
            vault,
            "--kvc",
            "test",
            "--kvi",
            "test-client",
            "--kvs",
            "test-secret",
            "--kvt",
            "test-tenant",
            "--timestamp-url",
            new URL("/timestamp", server.url).href,
            exe,
            msix,
          ],
          { stdout: "ignore", stderr: "pipe" },
        );
        const diagnostic = await new Response(child.stderr).text();
        expect(await child.exited, diagnostic).toBe(0);
        for (const path of [exe, msix]) {
          const thumbprints = execFileSync(
            Bun.which("pwsh") ?? "powershell.exe",
            [
              "-NoProfile",
              "-NonInteractive",
              "-Command",
              "$s = Get-AuthenticodeSignature -LiteralPath $env:SK_TEST_SIGNED_FILE; $s.SignerCertificate.Thumbprint; $s.TimeStamperCertificate.Thumbprint",
            ],
            { env: { ...process.env, SK_TEST_SIGNED_FILE: path }, encoding: "utf8" },
          )
            .trim()
            .split(/\s+/);
          expect(thumbprints).toEqual([
            certificate.fingerprint.replaceAll(":", ""),
            tsa.fingerprint.replaceAll(":", ""),
          ]);
        }
        expect(signatures).toBeGreaterThanOrEqual(2);
        expect(timestampRequests).toBeGreaterThanOrEqual(2);

        const previous = readFileSync(exe);
        await expect(
          signAuthenticode(
            exe,
            certificate.raw,
            async () => {
              throw new Error("vault unavailable");
            },
            "",
          ),
        ).rejects.toThrow("vault unavailable");
        expect(readFileSync(exe)).toEqual(previous);
        const offlineTsa = new URL("/unavailable", server.url).href;
        await expect(signAuthenticode(exe, certificate.raw, signDigest, offlineTsa)).rejects.toThrow("HRESULT");
        expect(readFileSync(exe)).toEqual(previous);
      } finally {
        await server.stop(true);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  30_000,
);
