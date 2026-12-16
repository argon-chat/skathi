const { subtle } = crypto;
declare const data: Uint8Array;
declare const key: CryptoKey;
declare const nameFromApp: string;
void crypto.subtle.digest("sHa-256", data);
void subtle.digest("HMAC", data);
void crypto.subtle.importKey("raw", data, { name: "RSA-PSS" }, false, ["sign"]);
void subtle.deriveKey("HKDF", key, "SHA-256", false, ["sign"]);
void subtle.wrapKey("raw", key, key, "AES-KW");
void subtle.encrypt("AES-KW", key, data);
void subtle.digest(nameFromApp, data);
void crypto.subtle.missing(data);
export function local(crypto: { subtle: { digest(name: string): void } }) {
  crypto.subtle.digest("other");
}
void subtle.deriveKey("HKDF", key, "PBKDF2", false, ["deriveBits"]);
void subtle.deriveKey("PBKDF2", key, { name: "HKDF" }, false, ["deriveBits"]);
void subtle.encapsulateBits("ML-KEM-768", key);
void subtle.decapsulateKey(nameFromApp, key, data, "AES-GCM", false, ["encrypt"]);
void subtle.encapsulateKey(nameFromApp, key, "RSA-OAEP", false, ["encrypt"]);
