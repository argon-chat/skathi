import { resolveAzureCredentials, type AzureCredentialOptions } from "./azure-credentials";
import { openAzureVault } from "./azure-key-vault";

export { signWindowsFiles, windowsSigningHook, type AzureSigningOptions } from "./windows-signing";

export async function createAzureSigner(options: AzureCredentialOptions, useVault: boolean, timestamp: string) {
  const credentials = resolveAzureCredentials(options, useVault);
  const vault = openAzureVault(credentials);
  const { certificate, signDigest } = await vault.certificateSigner();
  if (process.platform !== "win32") {
    const { signWithJsign } = await import("./portable-authenticode");
    return async (path: string) =>
      signWithJsign(path, vault.origin, credentials.kvc, await vault.accessToken(), timestamp, certificate);
  }
  const { signAuthenticode } = await import("./authenticode");
  return (path: string) => signAuthenticode(path, certificate, signDigest, timestamp);
}
