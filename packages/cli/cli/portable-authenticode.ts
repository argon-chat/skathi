import { copyFile, mkdtemp, rename, rm } from "node:fs/promises";
import { dirname, extname, join, resolve } from "node:path";
import { ConfigError } from "./config";

export async function signWithJsign(
  path: string,
  vaultUrl: string,
  certificateName: string,
  accessToken: string,
  timestampUrl: string,
): Promise<void> {
  const jsign = Bun.which("jsign");
  if (!jsign) throw new ConfigError("Install Jsign and add jsign to PATH to sign Windows artifacts on this host.");
  const env = { ...process.env };
  delete env.SIGN_KVS;
  delete env.AZURE_CLIENT_SECRET;
  env.SK_JSIGN_ACCESS_TOKEN = accessToken;

  const destination = resolve(path);
  const stage = await mkdtemp(join(dirname(destination), ".sk-sign-"));
  const file = `artifact${extname(destination)}`;
  const staged = join(stage, file);
  try {
    await copyFile(destination, staged);
    const args = [
      "--storetype",
      "AZUREKEYVAULT",
      "--keystore",
      new URL(vaultUrl).origin,
      "--storepass",
      "env:SK_JSIGN_ACCESS_TOKEN",
      "--alias",
      certificateName,
      "--alg",
      "SHA-256",
      "--tsaurl",
      timestampUrl,
      "--tsmode",
      "RFC3161",
      "--replace",
      file,
    ];
    const child = Bun.spawn([jsign, ...args], {
      cwd: stage,
      env,
      stdin: "ignore",
      stdout: "ignore",
      stderr: "ignore",
    });
    const status = await child.exited;
    if (status !== 0) {
      throw new ConfigError(
        `Jsign failed to sign ${path} (exit ${status}). Check the certificate name, Key Vault permissions and timestamp service.`,
      );
    }
    await rename(staged, destination);
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}
