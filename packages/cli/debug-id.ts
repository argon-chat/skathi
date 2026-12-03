import { createHash } from "node:crypto";

/**
 * The debug ID of a script: a version-4-shaped UUID from the first 16 bytes of the SHA-256 of its bytes, so the
 * host and the symbol upload derive the same ID without anything injected into the script.
 */
export function debugIdOf(script: string | Uint8Array): string {
  const b = createHash("sha256").update(script).digest().subarray(0, 16);
  b[6] = (b[6]! & 0x0f) | 0x40;
  b[8] = (b[8]! & 0x3f) | 0x80;
  const hex = b.toString("hex");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}
