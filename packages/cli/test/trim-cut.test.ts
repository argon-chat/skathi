// A cut executable, against the one it was made from: what stays keeps its address and its bytes, and the tables of the
// file no longer speak of what left.

import { expect, test } from "bun:test";
import { PAGE, peChecksum } from "../cli/image-sections";
import { cutHost, type TrimTable } from "../cli/trim/cut";
import { imagePe } from "../cli/trim/pe";

const RAW = 0x200;
const TEXT = 0x1000;
const RDATA = 0x9000;
const PDATA = 0x11000;
const RELOC = 0x12000;
const REMOVAL = RDATA + 0x40;
/** The functions with an unwind record, and the addresses with a relocation. */
const FUNCTIONS = [TEXT + 0x10, TEXT + 0x2800, TEXT + 0x7f00];
const POINTERS = [RDATA + 0x100, RDATA + 0x2100, RDATA + 0x2108, RDATA + 0x7000];

function executable(): Uint8Array {
  const u32s = (values: number[]) => new Uint8Array(new Uint32Array(values).buffer);
  const pages = new Map<number, number[]>();
  for (const p of POINTERS) {
    const page = p - (p % PAGE);
    pages.set(page, [...(pages.get(page) ?? []), 0xa000 | (p % PAGE)]);
  }
  const relocations = [...pages].flatMap(([page, list]) => {
    const entries = list.length % 2 ? [...list, 0] : list;
    return [...u32s([page, 8 + 2 * entries.length]), ...new Uint8Array(new Uint16Array(entries).buffer)];
  });
  const filled = (seed: number) => new Uint8Array(8 * PAGE).map((_, i) => (i * 7 + seed) & 0xff);
  const rdata = filled(3);
  rdata.fill(0, 0x40, 0x80);
  const sections = [
    { name: ".text", at: TEXT, data: filled(1), flags: 0x60000020 },
    { name: ".rdata", at: RDATA, data: rdata, flags: 0x40000040 },
    { name: ".pdata", at: PDATA, data: u32s(FUNCTIONS.flatMap((f) => [f, f + 0x20, RDATA + 0x20])), flags: 0x40000040 },
    { name: ".reloc", at: RELOC, data: new Uint8Array(relocations), flags: 0x42000040 },
  ];
  const headers = 0x400;
  const align = (n: number) => Math.ceil(n / RAW) * RAW;
  const out = new Uint8Array(headers + sections.reduce((n, s) => n + align(s.data.length), 0));
  const view = new DataView(out.buffer);
  const pe = 0x40;
  const optional = pe + 24;
  out.set(new TextEncoder().encode("MZ"));
  view.setUint32(0x3c, pe, true);
  out.set(new TextEncoder().encode("PE"), pe);
  view.setUint16(pe + 4, 0x8664, true);
  view.setUint16(pe + 6, sections.length, true);
  view.setUint16(pe + 20, 240, true);
  view.setUint16(optional, 0x20b, true);
  view.setUint32(optional + 32, PAGE, true);
  view.setUint32(optional + 36, RAW, true);
  view.setUint32(optional + 56, RELOC + PAGE, true);
  view.setUint32(optional + 60, headers, true);
  view.setUint32(optional + 108, 16, true);
  const directory = (i: number, at: number, size: number) => {
    view.setUint32(optional + 112 + 8 * i, at, true);
    view.setUint32(optional + 116 + 8 * i, size, true);
  };
  directory(3, PDATA, 12 * FUNCTIONS.length);
  directory(5, RELOC, relocations.length);
  let raw = headers;
  sections.forEach((s, i) => {
    const at = optional + 240 + 40 * i;
    out.set(new TextEncoder().encode(s.name), at);
    view.setUint32(at + 8, s.data.length, true);
    view.setUint32(at + 12, s.at, true);
    view.setUint32(at + 16, align(s.data.length), true);
    view.setUint32(at + 20, raw, true);
    view.setUint32(at + 36, s.flags, true);
    out.set(s.data, raw);
    raw += align(s.data.length);
  });
  return out;
}

const [A, B] = [
  { id: 1, name: "a", shown: "A", names: ["a"] },
  { id: 2, name: "b", shown: "B", names: ["b"] },
];
const table: TrimTable = {
  format: 1,
  sha256: "",
  parts: [A!, B!],
  removal: REMOVAL,
  groups: [
    // Not whole pages: 0x2800 bytes from the middle of a page.
    { when: [["a"]], ranges: [TEXT + 0x1800, 0x2800, RDATA + 0x2000, 0x2000] },
    { when: [["b"]], ranges: [TEXT + 0x6000, 0x10] },
    { when: [["a", "b"]], ranges: [TEXT + 0x4000, 0x1000] },
  ],
};

function relocated(bytes: Uint8Array): number[] {
  const pe = imagePe(bytes);
  const { at, size } = pe.directoryBytes(5)!;
  const found: number[] = [];
  for (let block = at; block < at + size; block += pe.u32(block + 4)) {
    for (let e = block + 8; e < block + pe.u32(block + 4); e += 2)
      if (pe.u16(e)) found.push(pe.u32(block) + (pe.u16(e) & 0xfff));
  }
  return found;
}

for (const [removed, gone] of [
  [
    [A!],
    [
      [TEXT + 0x1800, 0x2800],
      [RDATA + 0x2000, 0x2000],
    ],
  ],
  [
    [A!, B!],
    [
      [TEXT + 0x1800, 0x3800],
      [TEXT + 0x6000, 0x10],
      [RDATA + 0x2000, 0x2000],
    ],
  ],
] as const) {
  test(`without ${removed.map((p) => p.name).join(" and ")}`, () => {
    const whole = executable();
    const cut = cutHost(whole, table, removed);
    const [before, after] = [imagePe(whole), imagePe(cut)];
    const isGone = (rva: number) => gone.some(([at, size]) => rva >= at! && rva < at! + size!);
    const wrong: string[] = [];
    let fileBytes = 0;
    for (let rva = TEXT; rva < PDATA; rva++) {
      const at = after.offset(rva);
      if (at !== null) fileBytes++;
      if (isGone(rva)) {
        if (at !== null && cut[at] !== (rva < RDATA ? 0xcc : 0)) wrong.push(`left at ${rva.toString(16)}`);
      } else if (rva >= REMOVAL && rva < REMOVAL + 8) {
        const expected = removed.some((p) => p.id === rva - REMOVAL) ? 1 : 0;
        if (at === null || cut[at] !== expected) wrong.push(`removal byte ${rva - REMOVAL}`);
      } else if (at === null || cut[at] !== whole[before.offset(rva)!]) wrong.push(`lost at ${rva.toString(16)}`);
    }
    expect(wrong.slice(0, 5)).toEqual([]);
    // Whole pages leave the file; the ends of a range that share a page with something else stay in it.
    expect(16 * PAGE - fileBytes).toBe(removed.length === 1 ? 4 * PAGE : 5 * PAGE);

    expect(after.unwindRecords().map((r) => r.start)).toEqual(FUNCTIONS.filter((f) => !isGone(f)));
    expect(relocated(cut)).toEqual(POINTERS.filter((p) => !isGone(p)));

    // The loader refuses gaps and overlaps between sections.
    let next = TEXT;
    for (const s of after.list) {
      expect(s.virtualAddress).toBe(next);
      next += Math.ceil(s.virtualSize / PAGE) * PAGE;
    }
    expect(after.u32(after.optional + 56)).toBe(next);
    expect(after.u32(after.optional + 64)).toBe(peChecksum(cut, after.optional + 64));
  });
}

test("trimming reserves PE section headers for embedded workers and worklets", () => {
  const whole = executable();
  const before = imagePe(whole);
  const room = Math.floor((TEXT - before.table) / 40);
  const count = Math.floor((room - before.list.length - 6) / 3);
  const trimmed = imagePe(cutHost(whole, table, [A!], count));
  expect(trimmed.list.length + 3 * count + 6).toBeLessThanOrEqual(room);
  expect(trimmed.list.length).toBeLessThan(imagePe(cutHost(whole, table, [A!])).list.length);
});

test("cuts nothing out of a signed executable", () => {
  const signed = executable();
  new DataView(signed.buffer).setUint32(0x40 + 24 + 112 + 8 * 4 + 4, 8, true);
  expect(() => cutHost(signed, table, [A!])).toThrow();
});
