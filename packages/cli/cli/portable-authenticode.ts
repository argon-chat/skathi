import { copyFile, mkdtemp, rename, rm } from "node:fs/promises";
import { dirname, extname, join, resolve } from "node:path";
import { ConfigError } from "./config";

export function signWithJsign(
  path: string,
  vaultUrl: string,
  certificateName: string,
  accessToken: string,
  timestampUrl: string,
): Promise<void> {
  return runJsign(
    path,
    ["--storetype", "AZUREKEYVAULT", "--keystore", new URL(vaultUrl).origin, "--alias", certificateName],
    "SK_JSIGN_ACCESS_TOKEN",
    accessToken,
    timestampUrl,
    "the certificate name, Key Vault permissions and timestamp service",
  );
}

export function signPfxWithJsign(
  path: string,
  file: string,
  passwordEnv: string,
  password: string | undefined,
  timestampUrl: string,
) {
  return runJsign(
    path,
    ["--storetype", "PKCS12", "--keystore", file],
    passwordEnv,
    password ?? "",
    timestampUrl,
    "the PFX file, its password and the timestamp service",
  );
}

async function runJsign(
  path: string,
  keyOptions: string[],
  secretEnv: string,
  secret: string,
  timestampUrl: string,
  check: string,
) {
  const jsign = Bun.which("jsign");
  if (!jsign) throw new ConfigError("Install Jsign and add jsign to PATH to sign Windows artifacts on this host.");
  const env = { ...process.env };
  delete env.SIGN_KVS;
  delete env.AZURE_CLIENT_SECRET;
  env[secretEnv] = secret;

  const destination = resolve(path);
  const stage = await mkdtemp(join(dirname(destination), ".sk-sign-"));
  const file = `artifact${extname(destination)}`;
  const staged = join(stage, file);
  try {
    await copyFile(destination, staged);
    const args = [
      ...keyOptions,
      "--storepass",
      `env:${secretEnv}`,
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
      throw new ConfigError(`Jsign failed to sign ${path} (exit ${status}). Check ${check}.`);
    }
    await rename(staged, destination);
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}
