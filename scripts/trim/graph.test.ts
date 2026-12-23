import { expect, test } from "bun:test";
import { openObject } from "./coff";
import { guardOf, originsOf, references } from "./graph";

const BASE = 0x1_4000_0000n;
/** Where the section went, and the symbol all of its fields refer to. */
const RVA = 0x1000;
const SYMBOL = 0x5000;

test("a reference leads to its symbol, whatever the object adds to it", () => {
  const size = 40;
  // Each with the object's own number in the field, and what the linker counts from.
  const fields = [
    { what: "a call", type: 4, at: 0, own: 0, from: RVA + 4 },
    { what: "an instruction with an immediate behind the address", type: 4, at: 4, own: -1, from: RVA + 8 },
    { what: "the same by its own type", type: 5, at: 8, own: 0, from: RVA + 13 },
    { what: "the third entry of a relative table", type: 4, at: 12, own: 12, from: RVA + 16 },
    { what: "a member of what the symbol names", type: 4, at: 16, own: 0x300, from: RVA + 20 },
    { what: "an image-relative address", type: 3, at: 20, own: 0x40, from: 0 },
    { what: "a pointer", type: 1, at: 24, own: -8, from: 0 },
    { what: "a place in thread storage", type: 11, at: 32, own: 0, from: 0 },
  ];
  const object = new DataView(new ArrayBuffer(size + 10 * fields.length));
  const image = new DataView(new ArrayBuffer(size));
  fields.forEach(({ type, at, own, from }, i) => {
    object.setUint32(size + 10 * i, at, true);
    object.setUint16(size + 10 * i + 8, type, true);
    if (type === 1) {
      object.setBigInt64(at, BigInt(own), true);
      image.setBigInt64(at, BASE + BigInt(SYMBOL + own), true);
    } else {
      object.setInt32(at, own, true);
      image.setInt32(at, SYMBOL + own - from, true);
    }
  });
  const section = { data: 0, relocations: size, relocationCount: fields.length };
  const found = [...references({ rva: RVA, size }, { view: object }, section, image, 0, BASE)];
  expect(found.map(({ to }) => to)).toEqual(fields.filter((f) => f.type !== 11).map(() => SYMBOL));
});

test("sections with the same bytes are told apart", () => {
  // Two functions of the same bytes, and a jump table of each: only the numbers in its fields differ.
  const functions = [
    { name: "one", rva: 0x1000, table: 0x2010, cases: [4, 16] },
    { name: "two", rva: 0x1040, table: 0x2000, cases: [8, 24] },
  ];
  const sections = [
    ...functions.map(() => ({ name: ".text", size: 32, cases: [] as number[] })),
    ...functions.map(({ cases }) => ({ name: ".rdata", size: 8, cases })),
  ];
  const symbols = 20 + 40 * sections.length + 60 * sections.length;
  const bytes = new Uint8Array(symbols + 18 * functions.length + 4);
  const object = new DataView(bytes.buffer);
  const write = (at: number, text: string) => bytes.set(new TextEncoder().encode(text), at);
  object.setUint16(0, 0x8664, true);
  object.setUint16(2, sections.length, true);
  object.setUint32(8, symbols, true);
  object.setUint32(12, functions.length, true);
  sections.forEach(({ name, size, cases }, i) => {
    const header = 20 + 40 * i;
    const data = 20 + 40 * sections.length + 60 * i;
    write(header, name);
    object.setUint32(header + 16, size, true);
    object.setUint32(header + 20, data, true);
    object.setUint32(header + 24, data + size, true);
    object.setUint16(header + 32, cases.length, true);
    cases.forEach((to, k) => {
      object.setInt32(data + 4 * k, to + 4 * k, true);
      object.setUint32(data + size + 10 * k, 4 * k, true);
      object.setUint32(data + size + 10 * k + 4, i - functions.length, true);
      object.setUint16(data + size + 10 * k + 8, 4, true);
    });
  });
  functions.forEach(({ name }, i) => {
    write(symbols + 18 * i, name);
    object.setUint16(symbols + 18 * i + 12, i + 1, true);
    object.setUint8(symbols + 18 * i + 16, 2);
  });

  const image = new DataView(new ArrayBuffer(0x3000));
  for (const { rva, table, cases } of functions)
    cases.forEach((to, k) => image.setInt32(table + 4 * k, rva + to - table - 4, true));
  const pe = { bytes: new Uint8Array(image.buffer), view: image, base: BASE, offset: (rva: number) => rva };
  const chunk = (section: string, rva: number, size: number, symbols: string[]) => ({
    rva,
    size,
    out: section,
    object: "a.obj",
    section,
    symbols,
  });
  const chunks = [
    ...functions.map(({ name, rva }) => chunk(".text", rva, 32, [name])),
    ...functions.map(({ table }) => chunk(".rdata", table, 8, [])),
  ];
  const input = openObject("a.obj", 0, bytes);
  const origins = originsOf(chunks, new Map([["a.obj", [input]]]), pe);
  expect(origins.map((o) => o.map(({ section }) => input.sections.indexOf(section)))).toEqual([[0], [1], [2], [3]]);
});

test("a guard shares its section with nothing but its own cleanup", () => {
  const guard = "_RINvNtCs2LQ5zCYxa6z_5redjs4trim9part_bodyKt80_uNCNvCsh_6sk_app7run_app0EB4_";
  const cleanup = "?dtor$5@?0?_RINvNtCs2LQ5zCYxa6z_5redjs4trim9part_bodyKt80_uNCNvCsh_6sk_app7run_app0EB4_@4HA";
  expect(guardOf([guard, cleanup])).toBe(128);
  expect(guardOf(["_RNvCsh_6sk_app4quit"])).toBe(0);
  expect(() => guardOf([guard, "_RNvCsh_6sk_app4quit"])).toThrow();
  expect(() => guardOf(["_RNvCsh_6sk_app4quit", guard])).toThrow();
  expect(() => guardOf([guard, guard.replace("Kt80_", "Kt81_")])).toThrow();
});
