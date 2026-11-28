import { constants, publicDecrypt, X509Certificate } from "node:crypto";
import { copyFileSync, mkdtempSync, renameSync, rmSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { Worker } from "node:worker_threads";

type LocalFileCredential = { provider: "pfx"; bytes: Uint8Array; password?: string | undefined };
export type StoreCredential = {
  provider: "windows-store";
  thumbprint: string;
  storeLocation: "CurrentUser" | "LocalMachine";
};
type RemoteCredential = { provider: "remote"; certificate: Uint8Array; response: SharedArrayBuffer };
export type WindowsSigningKey = LocalFileCredential | StoreCredential | RemoteCredential;
export interface WindowsSignJob {
  path: string;
  key: WindowsSigningKey;
  timestampUrl: string;
}

/** Windows embeds and timestamps the signature. The remote key signs a SHA-256 digest. */
export async function signAuthenticode(
  path: string,
  certificate: Buffer,
  signDigest: (digest: Buffer) => Promise<Buffer>,
  timestampUrl: string,
): Promise<void> {
  const publicKey = new X509Certificate(certificate).publicKey;
  if (publicKey.asymmetricKeyType !== "rsa") throw new Error("The signing certificate must have an RSA public key.");
  const modulusBits = publicKey.asymmetricKeyDetails?.modulusLength;
  if (!modulusBits) throw new Error("Could not determine the signing certificate's RSA key length.");
  const response = new SharedArrayBuffer(4 + Math.ceil(modulusBits / 8));
  const status = new Int32Array(response, 0, 1);
  await signWindowsFile(path, timestampUrl, { provider: "remote", certificate, response }, async (digest) => {
    try {
      const signature = await signDigest(Buffer.from(digest));
      const digestInfo = publicDecrypt({ key: publicKey, padding: constants.RSA_PKCS1_PADDING }, signature);
      const sha256Header = Buffer.from("3031300d060960864801650304020105000420", "hex");
      if (!digestInfo.equals(Buffer.concat([sha256Header, digest]))) {
        throw new Error("The remote signature does not match the signing certificate and SHA-256 digest.");
      }
      new Uint8Array(response, 4).set(signature);
      Atomics.store(status, 0, signature.length);
    } catch (error) {
      Atomics.store(status, 0, -1);
      throw error;
    } finally {
      Atomics.notify(status, 0);
    }
  });
}

export async function signWindowsFile(
  path: string,
  timestampUrl: string,
  key: WindowsSigningKey,
  onDigest?: (digest: Uint8Array) => Promise<void>,
): Promise<void> {
  if (process.platform !== "win32") throw new Error("Native Authenticode signing requires Windows.");
  if (process.arch !== "x64" && process.arch !== "arm64") {
    throw new Error("Native Authenticode signing requires x64 or ARM64 Bun.");
  }
  const work = mkdtempSync(join(dirname(path), ".sk-sign-"));
  try {
    const staged = join(work, basename(path));
    copyFileSync(path, staged);
    const job: WindowsSignJob = { path: staged, key, timestampUrl };
    await new Promise<void>((resolve, reject) => {
      const worker = new Worker(new URL("./authenticode-windows.ts", import.meta.url), { workerData: job });
      let failure: unknown;
      if (onDigest)
        worker.on("message", (digest: Uint8Array) => {
          void onDigest(digest).catch((error) => {
            failure = error;
          });
        });
      worker.once("error", (error) => {
        failure ??= error;
      });
      worker.once("exit", (code) => {
        if (failure || code !== 0) reject(failure ?? new Error(`Windows signing worker exited with code ${code}.`));
        else resolve();
      });
    });
    renameSync(staged, path);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
