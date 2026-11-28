import { expect, test } from "bun:test";
import { X509Certificate } from "node:crypto";
import { rootCertificates } from "node:tls";
import { openAzureVault } from "../cli/azure-key-vault";
import { windowsSigningHook } from "../cli/azure-sign";

const credentials = {
  kvu: "https://release.vault.azure.net",
  kvc: "certificate",
  kvi: "client",
  kvs: "test +& secret",
  kvt: "tenant",
};

test("one scoped token signs SHA-256 digests with the certificate's versioned key", async () => {
  const cert = rootCertificates
    .map((pem) => new X509Certificate(pem))
    .find((c) => c.publicKey.asymmetricKeyType === "rsa")!;
  const digest = Buffer.alloc(32, 0xfa);
  const key = `${credentials.kvu}/keys/signing-key/version`;
  const calls: string[] = [];
  const vault = openAzureVault(credentials, async (url, init) => {
    calls.push(url);
    expect(init.redirect).toBe("error");
    if (calls.length === 1) {
      expect(url).toBe("https://login.microsoftonline.com/tenant/oauth2/v2.0/token");
      expect(init.method).toBe("POST");
      expect(init.body).toBeInstanceOf(URLSearchParams);
      expect(Object.fromEntries(init.body as URLSearchParams)).toEqual({
        client_id: credentials.kvi,
        client_secret: credentials.kvs,
        grant_type: "client_credentials",
        scope: "https://vault.azure.net/.default",
      });
      return Response.json({ access_token: "mock-token", expires_in: 3600 });
    }
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer mock-token");
    if (url.includes("/certificates/")) return Response.json({ kid: key, cer: cert.raw.toString("base64") });
    expect(init.body).toBe(JSON.stringify({ alg: "RS256", value: digest.toString("base64url") }));
    return Response.json({ value: "AQI" });
  });
  const signer = await vault.certificateSigner();
  expect(signer.certificate).toEqual(cert.raw);
  for (let i = 0; i < 2; i++) expect(await signer.signDigest(digest)).toEqual(Buffer.from([1, 2]));
  expect(calls.slice(1)).toEqual([
    `${credentials.kvu}/certificates/certificate?api-version=7.4`,
    `${key}/sign?api-version=7.4`,
    `${key}/sign?api-version=7.4`,
  ]);
});

test("a foreign key URL is rejected before sending it a token", async () => {
  const calls: string[] = [];
  const vault = openAzureVault(credentials, async (url) => {
    calls.push(url);
    return Response.json(
      calls.length === 1
        ? { access_token: "test", expires_in: 3600 }
        : { kid: "https://other.vault.azure.net/keys/other/version" },
    );
  });
  await expect(vault.certificateSigner()).rejects.toThrow("versioned key URL");
  expect(calls).toHaveLength(2);
  expect(() => openAzureVault({ ...credentials, kvu: "https://release.vault.azure.net.example.com" })).toThrow(
    "SIGN_KVU",
  );
});

test("authentication errors report the HTTP status without disclosing the response or the secret", async () => {
  const vault = openAzureVault(credentials, async () => new Response(credentials.kvs, { status: 403 }));
  await expect(vault.accessToken()).rejects.toThrow(
    /^Azure authentication failed \(HTTP 403\)\. Check the vault settings and service principal permissions\.$/,
  );
});

test("configured signing applies only to Windows and can be disabled without resolving credentials", () => {
  const config = { provider: "azure-key-vault", credentials: "powershell" } as const;
  expect(windowsSigningHook("linux", config)).toBeUndefined();
  expect(windowsSigningHook("windows", config, { enabled: false })).toBeUndefined();
  expect(windowsSigningHook("windows")).toBeUndefined();
  expect(() => windowsSigningHook("windows", config, { powershellVault: true, kvs: "test" })).toThrow("Choose either");
});
