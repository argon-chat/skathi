import { dlopen, FFIType, JSCallback, linkSymbols, ptr, toBuffer } from "bun:ffi";
import { extname, join, resolve } from "node:path";
import { parentPort, workerData } from "node:worker_threads";
import type { WindowsSignJob } from "./authenticode";

const { path, certificate, timestampUrl, response } = workerData as WindowsSignJob;
const system = join(process.env.SystemRoot ?? "C:\\Windows", "System32");
const { u64, u32, i32 } = FFIType;
const kernel = dlopen(join(system, "kernel32.dll"), {
  LocalAlloc: { args: [u32, u64], returns: u64 },
});
const crypto = dlopen(join(system, "crypt32.dll"), {
  CertCreateCertificateContext: { args: [u32, u64, u32], returns: u64 },
  CertFreeCertificateContext: { args: [u64], returns: i32 },
});
const signing = dlopen(join(system, "mssign32.dll"), {
  SignerSignEx3: {
    args: [u32, u64, u64, u64, u64, u32, u64, u64, u64, u64, u64, u64, u64, u64],
    returns: i32,
  },
  SignerFreeSignerContext: { args: [u64], returns: i32 },
});

const CALG_SHA_256 = 0x800c;
const SPC_DIGEST_SIGN_FLAG = 0x400;
const SPC_EXC_PE_PAGE_HASHES_FLAG = 0x10;
const E_FAIL = -2147467259;
const status = new Int32Array(response, 0, 1);
const callback = new JSCallback(
  (_cert, _context, algorithm: number, digest: bigint, length: number, blob: bigint) => {
    if (algorithm !== CALG_SHA_256 || length !== 32) return E_FAIL;
    Atomics.store(status, 0, 0);
    parentPort!.postMessage(Buffer.from(toBuffer(digest, 0, length)));
    Atomics.wait(status, 0, 0);
    const size = Atomics.load(status, 0);
    if (size <= 0) return E_FAIL;
    // SignerSignEx3 takes ownership of the signature and calls LocalFree.
    const bytes = kernel.symbols.LocalAlloc(0, size);
    if (!bytes) return E_FAIL;
    toBuffer(bytes, 0, size).set(new Uint8Array(response, 4, size));
    const result = toBuffer(blob, 0, 16);
    result.writeUInt32LE(size);
    result.writeBigUInt64LE(BigInt(bytes), 8);
    return 0;
  },
  { args: [u64, u64, u32, u64, u32, u64], returns: i32 },
);

// The 64-bit Win32 signer structures mix DWORDs and aligned pointers; their buffers must
// survive all callbacks, including garbage collection while waiting for the remote key.
const keep: Uint8Array[] = [];
function address(buffer: Uint8Array): bigint {
  keep.push(buffer);
  return BigInt(ptr(buffer));
}
function struct(size: number): Buffer {
  const buffer = Buffer.alloc(size);
  buffer.writeUInt32LE(size);
  return buffer;
}
function wide(value: string): bigint {
  return address(Buffer.from(value + "\0", "utf16le"));
}
const cert = crypto.symbols.CertCreateCertificateContext(1, address(certificate), certificate.length);
try {
  if (!cert) throw new Error("Windows could not read the signing certificate.");
  const file = struct(24);
  file.writeBigUInt64LE(wide(resolve(path)), 8);
  const subject = struct(32);
  subject.writeBigUInt64LE(address(Buffer.alloc(4)), 8);
  subject.writeUInt32LE(1, 16); // SIGNER_SUBJECT_FILE
  subject.writeBigUInt64LE(address(file), 24);
  const store = struct(32);
  store.writeBigUInt64LE(BigInt(cert), 8);
  store.writeUInt32LE(2, 16); // SIGNER_CERT_POLICY_CHAIN
  const signerCert = struct(24);
  signerCert.writeUInt32LE(2, 4); // SIGNER_CERT_STORE
  signerCert.writeBigUInt64LE(address(store), 8);
  const signature = struct(40);
  signature.writeUInt32LE(CALG_SHA_256, 4);
  const signInfo = struct(24);
  signInfo.writeBigUInt64LE(BigInt(callback.ptr!), 8);
  const timestampFlags = timestampUrl ? 2 : 0; // SIGNER_TIMESTAMP_RFC3161
  const oid = timestampUrl ? address(Buffer.from("2.16.840.1.101.3.4.2.1\0")) : 0n;
  const url = timestampUrl ? wide(timestampUrl) : 0n;
  const context = Buffer.alloc(8);
  const packageFile = [".msix", ".appx", ".msixbundle", ".appxbundle"].includes(extname(path).toLowerCase());
  const flags = SPC_DIGEST_SIGN_FLAG | (packageFile ? SPC_EXC_PE_PAGE_HASHES_FLAG : 0);
  const params = Buffer.alloc(104);
  const sip = Buffer.alloc(16);
  if (packageFile) {
    // The Appx SIP recursively invokes the signer with SIGNER_SIGN_EX3_PARAMS.
    params.writeUInt32LE(flags);
    params.writeBigUInt64LE(address(subject), 8);
    params.writeBigUInt64LE(address(signerCert), 16);
    params.writeBigUInt64LE(address(signature), 24);
    params.writeUInt32LE(timestampFlags, 40);
    params.writeBigUInt64LE(oid, 48);
    params.writeBigUInt64LE(url, 56);
    params.writeBigUInt64LE(address(signInfo), 72);
    params.writeBigUInt64LE(address(context), 80);
    sip.writeBigUInt64LE(address(params));
  }
  try {
    const hr = signing.symbols.SignerSignEx3(
      flags,
      address(subject),
      address(signerCert),
      address(signature),
      0,
      timestampFlags,
      oid,
      url,
      0,
      packageFile ? address(sip) : 0,
      address(context),
      0,
      address(signInfo),
      0,
    );
    if (hr !== 0) throw new Error(`Windows could not sign ${path} (HRESULT 0x${(hr >>> 0).toString(16)}).`);
  } finally {
    const signerContext = context.readBigUInt64LE();
    if (signerContext) signing.symbols.SignerFreeSignerContext(signerContext);
    const state = sip.readBigUInt64LE(8);
    if (state) {
      const vtable = toBuffer(state, 0, 8).readBigUInt64LE();
      const unknown = linkSymbols({
        Release: { ptr: toBuffer(vtable, 16, 8).readBigUInt64LE(), args: [u64], returns: u32 },
      });
      try {
        unknown.symbols.Release(state);
      } finally {
        unknown.close();
      }
    }
  }
} finally {
  if (cert) crypto.symbols.CertFreeCertificateContext(cert);
  callback.close();
  signing.close();
  crypto.close();
  kernel.close();
  keep.length = 0;
}
