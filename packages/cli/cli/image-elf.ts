import { imageLayout, PAGE } from "./image-sections";

const HEADER = 64;
const SEGMENT = 56;
const DYNAMIC = 384;
const HASH = 480;
const SYMBOLS = 496;
const STRINGS = 520;

/** A passive x86-64 ELF shared object. The first page carries all the loader metadata. */
export function elfScriptLibrary(image: Uint8Array): Uint8Array {
  const { size, codeOffset, executableSize } = imageLayout(image);
  const code = PAGE + codeOffset;
  const data = code + executableSize;
  const file = new Uint8Array(PAGE + size);
  file.set(image, PAGE);
  const view = new DataView(file.buffer);
  const u64 = (at: number, value: number) => view.setBigUint64(at, BigInt(value), true);
  file.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  view.setUint16(16, 3, true); // ET_DYN
  view.setUint16(18, 62, true); // EM_X86_64
  view.setUint32(20, 1, true);
  u64(32, HEADER);
  view.setUint16(52, HEADER, true);
  view.setUint16(54, SEGMENT, true);
  let count = 0;
  function segment(type: number, flags: number, offset: number, length: number, alignment: number) {
    const at = HEADER + count++ * SEGMENT;
    view.setUint32(at, type, true);
    view.setUint32(at + 4, flags, true);
    for (const field of [8, 16, 24]) u64(at + field, offset);
    u64(at + 32, length);
    u64(at + 40, length);
    u64(at + 48, alignment);
  }
  segment(1, 4, 0, code, PAGE);
  segment(1, 5, code, executableSize, PAGE);
  if (data < file.length) segment(1, 4, data, file.length - data, PAGE);
  segment(2, 4, DYNAMIC, HASH - DYNAMIC, 8);
  segment(0x6474e551, 6, 0, 0, 16); // PT_GNU_STACK
  view.setUint16(56, count, true);

  // DT_HASH, DT_STRTAB, DT_SYMTAB, DT_STRSZ, DT_SYMENT, DT_NULL. Only the null symbol exists.
  [4, HASH, 5, STRINGS, 6, SYMBOLS, 10, 1, 11, 24, 0, 0].forEach((value, i) => u64(DYNAMIC + i * 8, value));
  view.setUint32(HASH, 1, true);
  view.setUint32(HASH + 4, 1, true);
  return file;
}
