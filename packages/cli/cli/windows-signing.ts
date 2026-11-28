import { statSync } from "node:fs";
import { extname, relative, resolve } from "node:path";
import type { AzureCredentialOptions } from "./azure-credentials";
import {
  ConfigError,
  DEFAULT_PFX_PASSWORD_ENV,
  signingPasswordEnv,
  signingStoreLocation,
  signingThumbprint,
  timestampEndpoint,
  type WindowsSigningConfig,
} from "./config";
import type { Platform } from "./platform";

export interface AzureSigningOptions extends AzureCredentialOptions {
  enabled?: boolean | undefined;
  powershellVault?: boolean | undefined;
  timestampUrl?: string | undefined;
}

export interface WindowsSigningOptions extends AzureSigningOptions {
  provider?: WindowsSigningConfig["provider"] | undefined;
  pfx?: string | undefined;
  pfxPasswordEnv?: string | undefined;
  thumbprint?: string | undefined;
  storeLocation?: string | undefined;
}

/** Exclude the signing key even when an asset glob or --from also picks up a link to it. */
export function signingFileFilter(config?: WindowsSigningConfig, options?: WindowsSigningOptions) {
  const keys = new Set(
    [config?.provider === "pfx" ? config.file : undefined, options?.pfx]
      .filter((path): path is string => !!path)
      .map((path) => resolve(path)),
  );
  if (!keys.size) return undefined;
  const privateFiles = [...keys].map((path) => ({
    path,
    stat: statSync(path, { bigint: true, throwIfNoEntry: false }),
  }));
  return (path: string) => {
    const stat = statSync(path, { bigint: true, throwIfNoEntry: false });
    return privateFiles.every(
      (key) =>
        relative(key.path, path) !== "" && !(stat?.ino && key.stat?.ino === stat.ino && key.stat.dev === stat.dev),
    );
  };
}

export function windowsSigningHook(platform: Platform, config?: WindowsSigningConfig, options?: WindowsSigningOptions) {
  if (platform !== "windows") {
    if (options && options.enabled !== false) throw new ConfigError("Authenticode signing requires a Windows target.");
    return undefined;
  }
  if (options?.enabled === false || (!config && !options)) return undefined;
  const { kvu, kvc, kvi, kvs, kvt, powershellVault, timestampUrl, pfx, pfxPasswordEnv, thumbprint, storeLocation } =
    options ?? {};
  const direct = { kvu, kvc, kvi, kvs, kvt };
  const hasDirect = Object.values(direct).some((value) => value !== undefined);
  const providers = new Set<WindowsSigningConfig["provider"]>();
  if (options?.provider) providers.add(options.provider);
  if (hasDirect || powershellVault) providers.add("azure-key-vault");
  if (pfx !== undefined || pfxPasswordEnv !== undefined) providers.add("pfx");
  if (thumbprint !== undefined || storeLocation !== undefined) providers.add("windows-store");
  if (providers.size > 1)
    throw new ConfigError("Signing options select more than one provider. Choose azure, pfx or windows-store.");
  const provider = providers.values().next().value ?? config?.provider ?? "azure-key-vault";
  const timestamp = timestampEndpoint(
    timestampUrl ?? config?.timestampUrl ?? (process.env.SIGN_TR?.trim() || "http://timestamp.digicert.com"),
  );

  let start: () => Promise<(path: string) => Promise<void>>;
  if (provider === "pfx") {
    const file = pfx ?? (config?.provider === "pfx" ? config.file : undefined);
    if (!file?.trim()) throw new ConfigError('PFX signing requires --pfx <file> or "windows.sign.file".');
    const absolute = resolve(file);
    const env = pfxPasswordEnv ?? (config?.provider === "pfx" ? config.passwordEnv : undefined);
    const name = env === undefined ? DEFAULT_PFX_PASSWORD_ENV : signingPasswordEnv(env);
    start = async () => {
      const password = process.env[name];
      if (env !== undefined && password === undefined) throw new ConfigError(`Set ${name} to the PFX password.`);
      if (!statSync(absolute, { throwIfNoEntry: false })?.isFile())
        throw new ConfigError(`Signing PFX is not a file: ${absolute}`);
      if (process.platform !== "win32") {
        const { signPfxWithJsign } = await import("./portable-authenticode");
        return (path) => signPfxWithJsign(path, absolute, name, password, timestamp);
      }
      const { localAuthenticodeSigner } = await import("./local-authenticode");
      return localAuthenticodeSigner({ provider: "pfx", file: absolute, password }, timestamp);
    };
  } else if (provider === "windows-store") {
    if (process.platform !== "win32")
      throw new ConfigError("Signing with the Windows certificate store requires running sk on Windows.");
    const store = config?.provider === "windows-store" ? config : undefined;
    const hash = signingThumbprint(thumbprint ?? store?.thumbprint);
    const location = signingStoreLocation(storeLocation ?? store?.storeLocation ?? "CurrentUser");
    start = async () => {
      const { localAuthenticodeSigner } = await import("./local-authenticode");
      return localAuthenticodeSigner(
        { provider: "windows-store", thumbprint: hash, storeLocation: location },
        timestamp,
      );
    };
  } else {
    if (powershellVault && hasDirect)
      throw new ConfigError("Choose either --powershell-vault or direct Azure signing credentials.");
    const useVault =
      powershellVault ?? (!hasDirect && config?.provider === "azure-key-vault" && config.credentials === "powershell");
    start = async () => {
      const { createAzureSigner } = await import("./azure-sign");
      return createAzureSigner(direct, useVault, timestamp);
    };
  }
  let session: ReturnType<typeof start> | undefined;
  return async (path: string) => {
    session ??= start();
    const sign = await session;
    await sign(path);
  };
}

export async function signWindowsFiles(files: string[], options: WindowsSigningOptions) {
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
