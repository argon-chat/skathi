import { describe, expect, test } from "bun:test";
import { appendMachOImage, readMachOImage } from "../cli/image-macho";

const page = 16384;

function template(sections: string[] = [], signed = false) {
  const bytes = new Uint8Array(page + 128);
  const header = new DataView(bytes.buffer);
  const write = (at: number, value: number) => header.setUint32(at, value, true);
  write(0, 0xfeedfacf);
  write(4, 0x0100000c);
  write(12, 6);
  const textLength = 72 + 80 * sections.length;
  write(16, signed ? 5 : 4);
  write(20, textLength + 72 + 24 * 2 + (signed ? 16 : 0));
  const text = 32;
  write(text, 0x19);
  write(text + 4, textLength);
  bytes.set(new TextEncoder().encode("__TEXT"), text + 8);
  write(text + 32, page);
  write(text + 48, page);
  write(text + 56, 5);
  write(text + 60, 5);
  write(text + 64, sections.length);
  sections.forEach((name, i) => {
    const at = text + 72 + i * 80;
    bytes.set(new TextEncoder().encode(name), at);
    bytes.set(new TextEncoder().encode("__TEXT"), at + 16);
    write(at + 32, 4096);
    write(at + 48, 4096);
    if (name === "__const") {
      write(at + 40, 1);
      bytes[4096] = 123;
    }
  });
  const link = text + textLength;
  write(link, 0x19);
  write(link + 4, 72);
  bytes.set(new TextEncoder().encode("__LINKEDIT"), link + 8);
  write(link + 24, page);
  write(link + 32, page);
  write(link + 40, page);
  write(link + 48, 128);
  const uuid = link + 72;
  write(uuid, 0x1b);
  write(uuid + 4, 24);
  const symbols = uuid + 24;
  write(symbols, 2);
  write(symbols + 4, 24);
  write(symbols + 8, page);
  write(symbols + 16, page + 64);
  bytes[page] = 44;
  if (signed) {
    const signature = symbols + 24;
    write(signature, 0x1d);
    write(signature + 4, 16);
    write(signature + 8, page + 96);
    write(signature + 12, 32);
    bytes.fill(0xcc, page + 96);
  }
  return bytes;
}

function image() {
  const bytes = new Uint8Array(page * 3);
  const header = new DataView(bytes.buffer);
  header.setBigUint64(0, 0x3130544f414e5542n, true);
  header.setUint32(32, bytes.length, true);
  header.setUint32(40, page, true);
  header.setUint32(64, page, true);
  header.setUint32(72, 6, true);
  header.setUint8(91, 1);
  header.setUint8(93, 1);
  header.setUint32(120, 1024, true);
  header.setUint32(124, 8, true);
  header.setUint32(336, 1, true);
  [0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0].forEach((word, i) => {
    header.setUint32(page + 4 * i, word, true);
  });
  return bytes;
}

describe("Mach-O native image container", () => {
  test("preserves page-aligned image bytes and emits deterministic static unwind info", () => {
    const source = image();
    const empty = template();
    const dylib = appendMachOImage(empty, source);
    expect(appendMachOImage(empty, source)).toEqual(dylib);
    expect(appendMachOImage(empty, source, new Uint8Array())).toEqual(dylib);
    expect(readMachOImage(empty)).toBeNull();
    expect(readMachOImage(dylib)).toEqual(source);
    expect(dylib.subarray(2 * page, 5 * page)).toEqual(source);
    expect(dylib[5 * page]).toBe(44);
    const fields = new DataView(dylib.buffer, page);
    const entries = fields.getUint32(fields.getUint32(20, true) + 4, true) + 8;
    expect(fields.getUint32(entries, true)).toBe(3 * page);
    expect(fields.getUint32(entries + 4, true)).toBe(0x02000000);
    expect(fields.getUint32(entries + 8, true)).toBe(3 * page + 8);
    expect(fields.getUint32(entries + 12, true)).toBe(0x04000000);
    expect(fields.getUint32(entries + 16, true)).toBe(3 * page + 16);
    expect(fields.getUint32(entries + 20, true)).toBe(0x02000000);
    expect(new DataView(dylib.buffer).getUint32(32 + 152 * 4 + 72 + 24 + 8, true)).toBe(5 * page);
  });

  test.each(["present", "absent"])("preserves the anchor with the empty __text section %s", (status) => {
    const existing = status === "present";
    const names = existing ? ["__text", "__const"] : ["__const"];
    const input = Buffer.from(template(names, true));
    const original = Buffer.from(input);
    const source = image();
    const kernels = new Uint8Array(page + 20).fill(0x5b);
    const dylib = appendMachOImage(input, source, kernels);
    const header = new DataView(dylib.buffer);
    const read = (at: number) => header.getUint32(at, true);
    const u64 = (at: number) => Number(header.getBigUint64(at, true));
    const name = (at: number) => new TextDecoder().decode(dylib.subarray(at, at + 16)).split("\0")[0];
    expect(input).toEqual(original);
    expect(appendMachOImage(input, source, kernels)).toEqual(dylib);
    expect(read(16)).toBe(7);
    const text = 32;
    expect(name(text + 8)).toBe("__TEXT");
    expect([u64(text + 24), u64(text + 32), u64(text + 40), u64(text + 48)]).toEqual([0, page * 3, 0, page * 3]);
    expect([read(text + 56), read(text + 60), read(text + 64)]).toEqual([5, 5, 3]);
    const first = text + 72;
    const code = first + (existing ? 0 : 80);
    const anchor = first + (existing ? 80 : 0);
    expect(name(anchor)).toBe("__const");
    expect(read(anchor + 48)).toBe(4096);
    expect(dylib[4096]).toBe(123);
    expect([name(code), name(code + 16)]).toEqual(["__text", "__TEXT"]);
    expect([u64(code + 32), u64(code + 40), read(code + 48), read(code + 52), read(code + 64)]).toEqual([
      page,
      kernels.length,
      page,
      4,
      0x80000400,
    ]);
    expect(dylib.subarray(page, page + kernels.length)).toEqual(kernels);
    const unwind = first + 160;
    expect(name(unwind)).toBe("__unwind_info");
    const table = read(unwind + 48);
    expect(table).toBe(2 * page + 20);
    const entries = table + read(table + read(table + 20) + 4) + 8;
    expect([read(entries), read(entries + 8), read(entries + 16)]).toEqual([4 * page, 4 * page + 8, 4 * page + 16]);
    expect(readMachOImage(dylib)).toEqual(source);
    const link = text + read(text + 4) + 3 * 152;
    expect(name(link + 8)).toBe("__LINKEDIT");
    expect(u64(link + 40)).toBe(6 * page);
    expect(u64(link + 48)).toBe(96);
    expect(dylib.length).toBe(6 * page + 96);
    expect(dylib[6 * page]).toBe(44);
    const uuid = link + 72;
    expect(read(uuid)).toBe(0x1b);
    kernels[0] = 42;
    const other = appendMachOImage(input, source, kernels);
    expect(other.subarray(uuid + 8, uuid + 24)).not.toEqual(dylib.subarray(uuid + 8, uuid + 24));
  });

  test("rejects conflicting __TEXT sections or permissions", () => {
    expect(() => appendMachOImage(template(), image(), Uint8Array.of(1, 2, 3))).toThrow("four-byte instructions");
    const pack = (bytes: Uint8Array) => appendMachOImage(bytes, image(), Uint8Array.of(1, 2, 3, 4));
    const occupied = template(["__text"]);
    occupied[32 + 72 + 40] = 4;
    expect(() => pack(occupied)).toThrow("empty Mach-O __TEXT,__text");
    for (const name of ["__text", "__const"])
      expect(() => pack(template([name, name]))).toThrow("duplicate Mach-O template section");
    expect(() => pack(template(["__unwind_info"]))).toThrow("unexpected Mach-O template section");
    const relocated = template(["__text"]);
    relocated[32 + 72 + 60] = 1;
    expect(() => pack(relocated)).toThrow("invalid Mach-O template __TEXT section");
    const overlap = template(["__const"]);
    overlap[32 + 72 + 33] = 0x40;
    expect(() => pack(overlap)).toThrow("invalid Mach-O template __TEXT section");
    for (const [at, flags] of [
      [56, 7],
      [60, 1],
    ] as const) {
      const bad = template();
      bad[32 + at] = flags;
      expect(() => pack(bad)).toThrow("read-execute");
    }
  });

  test("rejects wide references, absolute images, invalid commands and truncated payloads", () => {
    const wide = image();
    wide[91] = 0;
    expect(() => appendMachOImage(template(), wide)).toThrow("narrow references");
    const input = image();
    input[93] = 0;
    expect(() => appendMachOImage(template(), input)).toThrow("position-independent");
    const empty = template();
    empty[36] = 7;
    expect(() => appendMachOImage(empty, image())).toThrow("invalid Mach-O load command size");
    const dylib = appendMachOImage(template(), image());
    expect(() => readMachOImage(dylib.subarray(0, 5 * page - 1))).toThrow("exceeds the container size");
  });
});
