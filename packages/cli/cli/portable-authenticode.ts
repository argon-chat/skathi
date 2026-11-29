import { randomBytes, X509Certificate } from "node:crypto";
import { copyFile, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, extname, join, resolve } from "node:path";
import { ConfigError } from "./config";
import { allowsCodeSigning, currentlyValid } from "./signing-certificate";

type JsignKey =
  | { provider: "azure"; vault: string; alias: string; token: string; certificate: Buffer | undefined }
  | { provider: "pfx"; bytes: Buffer; alias: string; password: string; passwordEnv: string };

function signingEnvironment(passwordEnv?: string) {
  const env = { ...process.env };
  delete env.SIGN_KVS;
  delete env.AZURE_CLIENT_SECRET;
  delete env.SK_SIGN_PFX_PASSWORD;
  if (passwordEnv) delete env[passwordEnv];
  return env;
}

export function signWithJsign(
  path: string,
  vaultUrl: string,
  certificateName: string,
  accessToken: string,
  timestampUrl: string,
  certificate?: Buffer,
): Promise<void> {
  return runJsign(
    path,
    { provider: "azure", vault: new URL(vaultUrl).origin, alias: certificateName, token: accessToken, certificate },
    timestampUrl,
  );
}

function pfxAlias(listing: string): string {
  const [header, ...entries] = listing.replaceAll("\r\n", "\n").split(/^Alias name: /m);
  const count = header?.match(/^Your keystore contains (\d+) entr(?:y|ies)$/m);
  const unreadable = () => new ConfigError("Could not read the PFX certificate list from Java keytool.");
  if (!count || Number(count[1]) !== entries.length) throw unreadable();
  const aliases = [];
  let outsideValidity = false;
  for (const entry of entries) {
    const metadata = /^([^\r\n]+)\nCreation date: [^\n]*\nEntry type: ([^\n]+)\n/.exec(entry);
    if (!metadata || entry.indexOf("\nEntry type:") !== entry.lastIndexOf("\nEntry type:")) throw unreadable();
    if (metadata[2] !== "PrivateKeyEntry") continue;
    const leaf = /^Certificate\[1\]:\n(-----BEGIN CERTIFICATE-----\n[\s\S]*?-----END CERTIFICATE-----)$/m.exec(entry);
    if (!leaf) throw unreadable();
    const certificate = new X509Certificate(leaf[1]!);
    if (!allowsCodeSigning(certificate)) continue;
    if (currentlyValid(certificate)) aliases.push(metadata[1]!);
    else outsideValidity = true;
  }
  if (!aliases.length && outsideValidity)
    throw new ConfigError("The PFX signing certificate is expired or not yet valid.");
  if (!aliases.length) throw new ConfigError("The PFX must contain a code-signing certificate and its private key.");
  if (aliases.length > 1)
    throw new ConfigError("The PFX contains multiple code-signing keys. Supply a PFX with a single signing identity.");
  return aliases[0]!;
}

export async function portablePfxSigner(
  file: string,
  passwordEnv: string,
  inputPassword: string | undefined,
  timestampUrl: string,
) {
  const javaHome = process.env.JAVA_HOME;
  const keytool =
    (javaHome && Bun.which(join(javaHome, "bin", process.platform === "win32" ? "keytool.exe" : "keytool"))) ||
    Bun.which("keytool");
  if (!keytool)
    throw new ConfigError("Set JAVA_HOME or add Java keytool to PATH to select a code-signing key from a PFX.");
  const work = await mkdtemp(join(tmpdir(), "sk-pfx-"));
  try {
    let bytes = await readFile(file);
    let password = inputPassword ?? "";
    const env = { ...signingEnvironment(passwordEnv), SK_JSIGN_INPUT_PASSWORD: password };
    const keytoolOutput = async (args: string[], extraEnv?: Record<string, string>) => {
      const child = Bun.spawn(
        [keytool, "-J-Duser.language=en", "-J-Duser.country=US", "-J-Dfile.encoding=UTF-8", ...args],
        {
          cwd: work,
          env: { ...env, ...extraEnv },
          stdin: "ignore",
          stdout: "pipe",
          stderr: "pipe",
        },
      );
      const [code, output, errors] = await Promise.all([
        child.exited,
        new Response(child.stdout).text(),
        new Response(child.stderr).text(),
      ]);
      if (code && /unable to locate a java runtime|no java runtime present/i.test(errors))
        throw new ConfigError("Java keytool could not find a Java runtime. Set JAVA_HOME to the JDK used by Jsign.");
      if (code)
        throw new ConfigError("Java keytool could not read the PFX signing key. Check the file and its password.");
      return output;
    };
    // Validate and sign the same snapshot even if a release job rotates the source file.
    await writeFile(join(work, "source.p12"), bytes, { mode: 0o600 });
    let alias = pfxAlias(
      await keytoolOutput([
        "-list",
        "-rfc",
        "-keystore",
        "source.p12",
        "-storetype",
        "PKCS12",
        "-storepass:env",
        "SK_JSIGN_INPUT_PASSWORD",
      ]),
    );
    // Jsign 7.6 repeatedly expands these prefixes in the resolved password. Rewrap just this key.
    if (/^(?:env|file):/.test(password)) {
      password = randomBytes(32).toString("hex");
      await keytoolOutput(
        [
          "-importkeystore",
          "-noprompt",
          "-srckeystore",
          "source.p12",
          "-srcstoretype",
          "PKCS12",
          "-srcstorepass:env",
          "SK_JSIGN_INPUT_PASSWORD",
          "-srcalias",
          alias,
          "-destalias",
          "signer",
          "-destkeystore",
          "signer.p12",
          "-deststoretype",
          "PKCS12",
          "-deststorepass:env",
          "SK_JSIGN_TEMP_PASSWORD",
          "-destkeypass:env",
          "SK_JSIGN_TEMP_PASSWORD",
        ],
        { SK_JSIGN_TEMP_PASSWORD: password },
      );
      bytes = await readFile(join(work, "signer.p12"));
      alias = "signer";
    }
    const key: JsignKey = { provider: "pfx", bytes, alias, password, passwordEnv };
    return (path: string) => runJsign(path, key, timestampUrl);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function runJsign(path: string, key: JsignKey, timestampUrl: string) {
  const jsign = Bun.which("jsign");
  if (!jsign) throw new ConfigError("Install Jsign and add jsign to PATH to sign Windows artifacts on this host.");
  const destination = resolve(path);
  const stage = await mkdtemp(join(dirname(destination), ".sk-sign-"));
  const file = `artifact${extname(destination)}`;
  const staged = join(stage, file);
  let keyDir: string | undefined;
  try {
    await copyFile(destination, staged);
    const env = signingEnvironment(key.provider === "pfx" ? key.passwordEnv : undefined);
    const secretEnv = key.provider === "azure" ? "SK_JSIGN_ACCESS_TOKEN" : "SK_JSIGN_STORE_PASSWORD";
    env[secretEnv] = key.provider === "azure" ? key.token : key.password;
    let keystore: string;
    if (key.provider === "pfx") {
      keyDir = await mkdtemp(join(tmpdir(), "sk-pfx-"));
      keystore = join(keyDir, "signer.p12");
      await writeFile(keystore, key.bytes, { mode: 0o600 });
    } else {
      keystore = key.vault;
      if (key.certificate) await writeFile(join(stage, "signing-certificate.cer"), key.certificate);
    }
    const args = [
      "--storetype",
      key.provider === "azure" ? "AZUREKEYVAULT" : "PKCS12",
      "--keystore",
      keystore,
      "--alias",
      key.alias,
      ...(key.provider === "azure" && key.certificate ? ["--certfile", "signing-certificate.cer"] : []),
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
      const check =
        key.provider === "azure"
          ? "the certificate name, Key Vault permissions and timestamp service"
          : "the PFX file, its password and the timestamp service";
      throw new ConfigError(`Jsign failed to sign ${path} (exit ${status}). Check ${check}.`);
    }
    await rename(staged, destination);
  } finally {
    await Promise.all([
      rm(stage, { recursive: true, force: true }),
      keyDir && rm(keyDir, { recursive: true, force: true }),
    ]);
  }
}
