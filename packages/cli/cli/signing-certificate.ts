import type { X509Certificate } from "node:crypto";

const keyUsageOid = Buffer.from([0x55, 0x1d, 0x0f]); // 2.5.29.15
const invalidDer = () => new Error("The signing certificate contains an invalid DER field.");

function derFields(bytes: Buffer) {
  const fields: { tag: number; value: Buffer }[] = [];
  for (let offset = 0; offset < bytes.length;) {
    const tag = bytes[offset++]!;
    let length = bytes[offset++];
    if (length === undefined || (tag & 0x1f) === 0x1f) throw invalidDer();
    if (length >= 0x80) {
      const width = length & 0x7f;
      if (width < 1 || width > 4 || offset + width > bytes.length) throw invalidDer();
      length = bytes.readUIntBE(offset, width);
      offset += width;
    }
    if (offset + length > bytes.length) throw invalidDer();
    fields.push({ tag, value: bytes.subarray(offset, offset + length) });
    offset += length;
  }
  return fields;
}

function unwrap(bytes: Buffer, tag: number) {
  const [field, extra] = derFields(bytes);
  if (field?.tag !== tag || extra) throw invalidDer();
  return field.value;
}

export function allowsCodeSigning(certificate: X509Certificate): boolean {
  // Node exposes Extended Key Usage under keyUsage. The separate Key Usage BIT STRING
  // lives in TBSCertificate.extensions [3] and controls which operations the key permits.
  const eku = certificate.keyUsage;
  if (eku && !eku.includes("1.3.6.1.5.5.7.3.3") && !eku.includes("2.5.29.37.0")) return false;
  const [tbs] = derFields(unwrap(certificate.raw, 0x30));
  if (tbs?.tag !== 0x30) throw invalidDer();
  const extensions = derFields(tbs.value).find(({ tag }) => tag === 0xa3);
  if (!extensions) return true;
  for (const ext of derFields(unwrap(extensions.value, 0x30))) {
    if (ext.tag !== 0x30) throw invalidDer();
    const fields = derFields(ext.value);
    const oid = fields[0];
    if (oid?.tag !== 6 || !oid.value.equals(keyUsageOid)) continue;
    const encoded = fields.at(-1);
    if (encoded?.tag !== 4) throw invalidDer();
    const bits = unwrap(encoded.value, 3);
    if (bits.length < 2 || bits[0]! > 7) throw invalidDer();
    return (bits[1]! & 0x80) !== 0; // digitalSignature is bit zero, most significant first.
  }
  return true;
}

export function currentlyValid(certificate: X509Certificate): boolean {
  const now = Date.now();
  return Date.parse(certificate.validFrom) <= now && now <= Date.parse(certificate.validTo);
}
