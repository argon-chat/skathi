import { readFileSync } from "node:fs";
import { signWindowsFile, type StoreCredential, type WindowsSigningKey } from "./authenticode";

export type LocalCertificateSource = StoreCredential | { provider: "pfx"; file: string; password?: string | undefined };

export function localAuthenticodeSigner(source: LocalCertificateSource, timestampUrl: string) {
  let key: WindowsSigningKey | undefined;
  return async (path: string) => {
    key ??=
      source.provider === "pfx"
        ? { provider: "pfx", bytes: readFileSync(source.file), password: source.password }
        : source;
    await signWindowsFile(path, timestampUrl, key);
  };
}
