import { dlopen, FFIType, JSCallback, linkSymbols, ptr, toBuffer } from "bun:ffi";
import { X509Certificate } from "node:crypto";
import { extname, join, resolve } from "node:path";
import { parentPort, workerData } from "node:worker_threads";
import type { WindowsSignJob } from "./authenticode";
import { readPe } from "./pe";
import { allowsCodeSigning, currentlyValid } from "./signing-certificate";

const { path, key, timestampUrl } = workerData as WindowsSignJob;
const system = join(process.env.SystemRoot ?? "C:\\Windows", "System32");
const { u64, u32, i32 } = FFIType;
const kernel = dlopen(join(system, "kernel32.dll"), {
  LocalAlloc: { args: [u32, u64], returns: u64 },
});
const crypto = dlopen(join(system, "crypt32.dll"), {
  CertCreateCertificateContext: { args: [u32, u64, u32], returns: u64 },
  CertDuplicateCertificateContext: { args: [u64], returns: u64 },
  CertFreeCertificateContext: { args: [u64], returns: i32 },
  PFXImportCertStore: { args: [u64, u64, u32], returns: u64 },
  CertOpenStore: { args: [u64, u32, u64, u32, u64], returns: u64 },
  CertCloseStore: { args: [u64, u32], returns: i32 },
  CertFindCertificateInStore: { args: [u64, u32, u32, u32, u64, u64], returns: u64 },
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
const SIG_APPEND = 0x1000;
const E_FAIL = -2147467259;
function remoteCallback(response: SharedArrayBuffer) {
  const status = new Int32Array(response, 0, 1);
  return new JSCallback(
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
}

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
function blob(bytes: Uint8Array): bigint {
  const descriptor = Buffer.alloc(16);
  descriptor.writeUInt32LE(bytes.length);
  descriptor.writeBigUInt64LE(address(bytes), 8);
  return address(descriptor);
}

function certificateAt(context: bigint): X509Certificate {
  const data = toBuffer(context, 0, 24);
  return new X509Certificate(toBuffer(data.readBigUInt64LE(8), 0, data.readUInt32LE(16)));
}

const callback = key.provider === "remote" ? remoteCallback(key.response) : undefined;
let cert = 0n;
let certStore = 0n;
try {
  if (key.provider === "remote") {
    cert = BigInt(crypto.symbols.CertCreateCertificateContext(1, address(key.certificate), key.certificate.length));
    if (!cert) throw new Error("Windows could not read the signing certificate.");
  } else if (key.provider === "pfx") {
    if (key.bytes.length === 0) throw new Error("The PFX file is empty. Supply a PKCS#12 signing identity.");
    if (key.password?.includes("\0")) throw new Error("A PFX password cannot contain a null character.");
    const password = Buffer.from((key.password ?? "") + "\0", "utf16le");
    try {
      // PKCS12_NO_PERSIST_KEY | PKCS12_ALWAYS_CNG_KSP keeps the imported keys in this worker.
      certStore = BigInt(crypto.symbols.PFXImportCertStore(blob(key.bytes), address(password), 0x8200));
    } finally {
      password.fill(0);
    }
    if (!certStore) throw new Error("Windows could not open the PFX. Check the file and its password.");
    const CERT_FIND_HAS_PRIVATE_KEY = 21 << 16;
    let candidate = 0n;
    let outsideValidity = false;
    try {
      while (
        (candidate = BigInt(
          crypto.symbols.CertFindCertificateInStore(certStore, 1, 0, CERT_FIND_HAS_PRIVATE_KEY, 0, candidate),
        ))
      ) {
        const leaf = certificateAt(candidate);
        if (!allowsCodeSigning(leaf)) continue;
        if (!currentlyValid(leaf)) {
          outsideValidity = true;
          continue;
        }
        if (cert)
          throw new Error("The PFX contains multiple code-signing keys. Supply a PFX with a single signing identity.");
        cert = BigInt(crypto.symbols.CertDuplicateCertificateContext(candidate));
      }
    } finally {
      if (candidate) crypto.symbols.CertFreeCertificateContext(candidate);
    }
    if (!cert && outsideValidity) throw new Error("The PFX signing certificate is expired or not yet valid.");
    if (!cert) throw new Error("The PFX must contain a code-signing certificate and its private key.");
  } else {
    const location = key.storeLocation === "LocalMachine" ? 0x20000 : 0x10000;
    // CERT_STORE_PROV_SYSTEM_W, opened existing and read-only.
    certStore = BigInt(crypto.symbols.CertOpenStore(10, 0, 0, location | 0xc000, wide("MY")));
    if (!certStore) throw new Error(`Windows could not open the ${key.storeLocation}\\My certificate store.`);
    if (!/^[a-f0-9]{40}$/i.test(key.thumbprint))
      throw new Error("The certificate thumbprint must contain 40 hexadecimal digits.");
    const CERT_FIND_SHA1_HASH = 1 << 16;
    cert = BigInt(
      crypto.symbols.CertFindCertificateInStore(
        certStore,
        1,
        0,
        CERT_FIND_SHA1_HASH,
        blob(Buffer.from(key.thumbprint, "hex")),
        0,
      ),
    );
    if (!cert) throw new Error(`No certificate with that thumbprint was found in ${key.storeLocation}\\My.`);
    const leaf = certificateAt(cert);
    if (!allowsCodeSigning(leaf)) throw new Error("The selected certificate does not allow code signing.");
    if (!currentlyValid(leaf)) throw new Error("The selected certificate is expired or not yet valid.");
  }
  const file = struct(24);
  file.writeBigUInt64LE(wide(resolve(path)), 8);
  const subject = struct(32);
  subject.writeBigUInt64LE(address(Buffer.alloc(4)), 8);
  subject.writeUInt32LE(1, 16); // SIGNER_SUBJECT_FILE
  subject.writeBigUInt64LE(address(file), 24);
  const store = struct(32);
  store.writeBigUInt64LE(cert, 8);
  store.writeUInt32LE(2, 16); // SIGNER_CERT_POLICY_CHAIN
  store.writeBigUInt64LE(certStore, 24);
  const signerCert = struct(24);
  signerCert.writeUInt32LE(2, 4); // SIGNER_CERT_STORE
  signerCert.writeBigUInt64LE(address(store), 8);
  const signature = struct(40);
  signature.writeUInt32LE(CALG_SHA_256, 4);
  let signInfo = 0n;
  if (callback) {
    const info = struct(24);
    info.writeBigUInt64LE(BigInt(callback.ptr!), 8);
    signInfo = address(info);
  }
  const timestampFlags = timestampUrl ? 2 : 0; // SIGNER_TIMESTAMP_RFC3161
  const oid = timestampUrl ? address(Buffer.from("2.16.840.1.101.3.4.2.1\0")) : 0n;
  const url = timestampUrl ? wide(timestampUrl) : 0n;
  const context = Buffer.alloc(8);
  const packageFile = [".msix", ".appx", ".msixbundle", ".appxbundle"].includes(extname(path).toLowerCase());
  // A file that carries a signature keeps it: this one is added beside it.
  const append = !packageFile && readPe(path).security.size > 0;
  const flags =
    (callback ? SPC_DIGEST_SIGN_FLAG : 0) | (packageFile ? SPC_EXC_PE_PAGE_HASHES_FLAG : 0) | (append ? SIG_APPEND : 0);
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
    params.writeBigUInt64LE(signInfo, 72);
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
      signInfo,
      0,
    );
    if (hr !== 0) {
      const code = hr >>> 0;
      if (key.provider === "windows-store" && [0x8009000d, 0x80090016, 0x8009200b].includes(code))
        throw new Error(
          "The selected certificate has no accessible private key. Check the certificate and key permissions.",
        );
      throw new Error(`Windows could not sign ${path} (HRESULT 0x${code.toString(16)}).`);
    }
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
  if (certStore) crypto.symbols.CertCloseStore(certStore, 0);
  callback?.close();
  signing.close();
  crypto.close();
  kernel.close();
  keep.length = 0;
}
