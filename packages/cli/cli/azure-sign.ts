import { statSync } from "node:fs";
import { extname, resolve } from "node:path";
import { resolveAzureCredentials, type AzureCredentialOptions } from "./azure-credentials";
import { openAzureVault } from "./azure-key-vault";
import { ConfigError, timestampEndpoint, type WindowsSigningConfig } from "./config";
import type { Platform } from "./platform";

export interface AzureSigningOptions extends AzureCredentialOptions {
  enabled?: boolean | undefined;
  powershellVault?: boolean | undefined;
  timestampUrl?: string | undefined;
}

export function windowsSigningHook(platform: Platform, config?: WindowsSigningConfig, options?: AzureSigningOptions) {
  if (platform !== "windows") {
    if (options && options.enabled !== false)
      throw new ConfigError("Azure Authenticode signing requires a Windows target.");
    return undefined;
  }
  if (options?.enabled === false || (!config && !options)) return undefined;
  const { kvu, kvc, kvi, kvs, kvt, powershellVault, timestampUrl } = options ?? {};
  const direct = { kvu, kvc, kvi, kvs, kvt };
  const hasDirect = Object.values(direct).some((value) => value !== undefined);
  if (powershellVault && hasDirect)
    throw new ConfigError("Choose either --powershell-vault or direct Azure signing credentials.");
  const useVault = powershellVault ?? (!hasDirect && config?.credentials === "powershell");
  const timestamp = timestampEndpoint(
    timestampUrl ?? config?.timestampUrl ?? (process.env.SIGN_TR?.trim() || "http://timestamp.digicert.com"),
  );

  async function start() {
    const credentials = resolveAzureCredentials(direct, useVault);
    const vault = openAzureVault(credentials);
    if (process.platform !== "win32") {
      const { signWithJsign } = await import("./portable-authenticode");
      return async (path: string) =>
        signWithJsign(path, vault.origin, credentials.kvc, await vault.accessToken(), timestamp);
    }
    const { signAuthenticode } = await import("./authenticode");
    const { certificate, signDigest } = await vault.certificateSigner();
    return (path: string) => signAuthenticode(path, certificate, signDigest, timestamp);
  }
  let session: ReturnType<typeof start> | undefined;
  return async (path: string) => {
    session ??= start();
    const sign = await session;
    await sign(path);
  };
}

export async function signWindowsFiles(files: string[], options: AzureSigningOptions) {
  const paths = [...new Set(files.map((file) => resolve(file)))];
  for (const path of paths) {
    if (![".exe", ".dll", ".msix", ".appx"].includes(extname(path).toLowerCase()))
      throw new ConfigError(`sk sign supports .exe, .dll, .msix and .appx files: ${path}`);
    if (!statSync(path, { throwIfNoEntry: false })?.isFile())
      throw new ConfigError(`Signing input is not a file: ${path}`);
  }
  const sign = windowsSigningHook("windows", undefined, { ...options, enabled: true })!;
  for (const path of paths) {
    await sign(path);
    console.log(`Signed ${path}`);
  }
}
