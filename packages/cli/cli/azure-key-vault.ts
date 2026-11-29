import { X509Certificate } from "node:crypto";
import type { AzureCredentials } from "./azure-credentials";
import { ConfigError } from "./config";
import { allowsCodeSigning, currentlyValid } from "./signing-certificate";

const clouds = [
  { suffix: "vault.azure.net", authority: "login.microsoftonline.com" },
  { suffix: "vault.usgovcloudapi.net", authority: "login.microsoftonline.us" },
  { suffix: "vault.azure.cn", authority: "login.chinacloudapi.cn" },
];
const apiVersion = "7.4";

type HttpRequest = (url: string, options: RequestInit) => Promise<Response>;

async function requestJson(
  request: HttpRequest,
  operation: string,
  url: string,
  options: RequestInit,
): Promise<Record<string, unknown>> {
  let response: Response;
  try {
    response = await request(url, { ...options, redirect: "error", signal: AbortSignal.timeout(60_000) });
  } catch {
    throw new ConfigError(`Azure ${operation} failed to connect. Check network access to the signing service.`);
  }
  if (!response.ok)
    throw new ConfigError(
      `Azure ${operation} failed (HTTP ${response.status}). Check the vault settings and service principal permissions.`,
    );
  const body: unknown = await response.json().catch(() => null);
  if (!body || typeof body !== "object" || Array.isArray(body))
    throw new ConfigError(`Azure ${operation} returned an invalid response.`);
  return body as Record<string, unknown>;
}

/** The certificate response supplies the exact key version to use, including when a certificate rotates. */
export function openAzureVault(credentials: AzureCredentials, request: HttpRequest = fetch) {
  const { kvu, kvc, kvi, kvs, kvt } = credentials;
  const vault = URL.parse(kvu);
  const cloud = clouds.find(({ suffix }) => vault?.hostname.endsWith(`.${suffix}`));
  if (
    !cloud ||
    !vault ||
    vault.protocol !== "https:" ||
    vault.username ||
    vault.password ||
    vault.port ||
    vault.search ||
    vault.hash ||
    vault.pathname !== "/" ||
    !/^[a-z0-9-]+$/i.test(vault.hostname.slice(0, -cloud.suffix.length - 1))
  )
    throw new ConfigError(
      "SIGN_KVU must be an Azure Key Vault HTTPS origin, such as https://my-vault.vault.azure.net.",
    );
  if (!/^[a-z0-9-]+$/i.test(kvc)) throw new ConfigError("SIGN_KVC must be an Azure Key Vault certificate name.");
  if (!/^[a-z0-9][a-z0-9.-]*$/i.test(kvt)) throw new ConfigError("SIGN_KVT must be a tenant ID or tenant domain.");
  const tokenUrl = `https://${cloud.authority}/${kvt}/oauth2/v2.0/token`;
  const scope = `https://${cloud.suffix}/.default`;
  const origin = vault.origin;
  let token: string;
  let expiresAt = 0;

  async function accessToken(): Promise<string> {
    if (Date.now() + 60_000 < expiresAt) return token;
    const reply = await requestJson(request, "authentication", tokenUrl, {
      method: "POST",
      body: new URLSearchParams({
        grant_type: "client_credentials",
        client_id: kvi,
        client_secret: kvs,
        scope,
      }),
    });
    if (typeof reply.access_token !== "string" || !reply.access_token.trim())
      throw new ConfigError("Azure authentication returned no access token.");
    token = reply.access_token;
    expiresAt = Date.now() + Number(reply.expires_in ?? 0) * 1000;
    return token;
  }

  async function certificateSigner() {
    const reply = await requestJson(
      request,
      "certificate lookup",
      `${origin}/certificates/${kvc}?api-version=${apiVersion}`,
      {
        headers: { Authorization: `Bearer ${await accessToken()}` },
      },
    );
    const key = typeof reply.kid === "string" ? URL.parse(reply.kid) : null;
    if (
      !key ||
      key.origin !== origin ||
      key.username ||
      key.password ||
      key.search ||
      key.hash ||
      !/^\/keys\/[a-z0-9-]+\/[a-z0-9-]+$/i.test(key.pathname)
    )
      throw new ConfigError("Azure returned an invalid versioned key URL for the signing certificate.");
    let cert: X509Certificate;
    try {
      cert = new X509Certificate(Buffer.from(typeof reply.cer === "string" ? reply.cer : "", "base64"));
    } catch {
      throw new ConfigError("Azure returned an invalid signing certificate.");
    }
    if (cert.publicKey.asymmetricKeyType !== "rsa")
      throw new ConfigError("Azure signing requires an RSA code-signing certificate.");
    if (!allowsCodeSigning(cert)) throw new ConfigError("The Azure signing certificate does not allow code signing.");
    if (!currentlyValid(cert)) throw new ConfigError("The Azure signing certificate is expired or not yet valid.");
    const signUrl = `${key.origin}${key.pathname}/sign?api-version=${apiVersion}`;
    return {
      certificate: cert.raw,
      async signDigest(digest: Buffer): Promise<Buffer> {
        if (digest.length !== 32) throw new ConfigError("Azure RS256 signing requires a SHA-256 digest.");
        const result = await requestJson(request, "digest signing", signUrl, {
          method: "POST",
          headers: { Authorization: `Bearer ${await accessToken()}`, "Content-Type": "application/json" },
          body: JSON.stringify({ alg: "RS256", value: digest.toString("base64url") }),
        });
        if (typeof result.value !== "string" || !/^[A-Za-z0-9_-]+$/.test(result.value))
          throw new ConfigError("Azure returned an invalid RSA signature.");
        return Buffer.from(result.value, "base64url");
      },
    };
  }
  return { origin, accessToken, certificateSigner };
}
