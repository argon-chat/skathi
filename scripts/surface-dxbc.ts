import { dlopen, FFIType, linkSymbols, read, toBuffer } from "bun:ffi";
import { join } from "node:path";

const { i32, ptr, u32, u64 } = FFIType;
const flags = (1 << 11) | (1 << 15) | (1 << 18); // /Ges /O3 /WX

function takeBlob(slot: Buffer): Buffer | undefined {
  const blob = slot.readBigUInt64LE();
  if (!blob) return;
  // ID3DBlob inherits IUnknown. Its two methods follow QueryInterface, AddRef and Release.
  const table = read.u64(blob);
  const methods = linkSymbols({
    Release: { ptr: read.u64(table, 16), args: [u64], returns: u32 },
    GetBufferPointer: { ptr: read.u64(table, 24), args: [u64], returns: u64 },
    GetBufferSize: { ptr: read.u64(table, 32), args: [u64], returns: u64 },
  });
  try {
    const data = methods.symbols.GetBufferPointer(blob);
    const size = Number(methods.symbols.GetBufferSize(blob));
    return Buffer.from(toBuffer(data, 0, size));
  } finally {
    methods.symbols.Release(blob);
    methods.close();
  }
}

export function compileSurfaceDxbc(hlsl: string, profiles: readonly string[]): Buffer[] {
  if (process.platform !== "win32" || (process.arch !== "x64" && process.arch !== "arm64")) {
    throw new Error("Generate the surface DXBC shaders on 64-bit Windows.");
  }
  const path = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "d3dcompiler_47.dll");
  const compiler = dlopen(path, {
    D3DCompile: { args: [ptr, u64, ptr, ptr, ptr, ptr, ptr, u32, u32, ptr, ptr], returns: i32 },
  });
  try {
    const source = Buffer.from(hlsl + "\0");
    return profiles.map((profile) => {
      const code = Buffer.alloc(8);
      const errors = Buffer.alloc(8);
      const hr = compiler.symbols.D3DCompile(
        source,
        source.length - 1,
        null,
        null,
        null,
        Buffer.from(profile.slice(0, 2) + "\0"),
        Buffer.from(profile + "\0"),
        flags,
        0,
        code,
        errors,
      );
      const binary = takeBlob(code);
      const message = takeBlob(errors)?.toString().replace(/\0+$/, "").trim();
      if (hr < 0 || !binary) {
        const reason = message || `HRESULT 0x${(hr >>> 0).toString(16)}`;
        throw new Error(`Surface shader ${profile} failed to compile. ${reason}`);
      }
      return binary;
    });
  } finally {
    compiler.close();
  }
}
