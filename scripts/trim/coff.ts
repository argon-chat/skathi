// The linker's side of trimming: lld-link's /LLDMAP, and the archives and COFF objects of its /reproduce folder.

import { readdirSync, readFileSync } from "node:fs";
import { basename, join } from "node:path";

/** An input section the link kept. */
export interface Chunk {
  rva: number;
  size: number;
  /** The section of the image it went to. */
  out: string;
  object: string;
  section: string;
  symbols: string[];
}

/** The chunks of an /LLDMAP file, in the order of their addresses. */
export function readMap(path: string): Chunk[] {
  const chunks: Chunk[] = [];
  let out = "";
  const text = readFileSync(path, "latin1");
  for (let at = text.indexOf("\n") + 1; at > 0 && at < text.length;) {
    let end = text.indexOf("\n", at);
    if (end < 0) end = text.length;
    const line = text.slice(at, text[end - 1] === "\r" ? end - 1 : end);
    at = end + 1;
    if (line.length <= 24) continue;
    if (line[24] !== " ") out = line.slice(24).trim();
    else if (line[32] !== " ") {
      const where = line.slice(32);
      const open = where.endsWith(")") ? where.lastIndexOf(":(") : -1;
      chunks.push({
        rva: parseInt(line.slice(0, 8), 16),
        size: parseInt(line.slice(9, 17), 16),
        out,
        object: open < 0 ? where : where.slice(0, open),
        section: open < 0 ? "" : where.slice(open + 2, -1),
        symbols: [],
      });
    } else chunks.at(-1)?.symbols.push(line.slice(40).trim());
  }
  if (!chunks.length) throw new Error(`${path} lists no sections; was it written by lld-link /LLDMAP?`);
  return chunks.sort((a, b) => a.rva - b.rva);
}

/** A section of an object; the offsets are from the object's start. */
export interface Section {
  name: string;
  size: number;
  data: number;
  relocations: number;
  relocationCount: number;
  header: number;
}

export interface Input {
  /** The file on disk, and where the object begins in it. */
  file: string;
  at: number;
  bytes: Uint8Array;
  view: DataView;
  sections: Section[];
  symbols: SymbolTable;
}

interface SymbolTable {
  at: number;
  count: number;
  /** 18 bytes a record, or 20 in a /bigobj object. */
  size: number;
}

const latin1 = new TextDecoder("latin1");
const text = (bytes: Uint8Array, from: number, to: number) => latin1.decode(bytes.subarray(from, to));
const zeroEnded = (bytes: Uint8Array, from: number) => text(bytes, from, bytes.indexOf(0, from));

function readObject(bytes: Uint8Array): Pick<Input, "sections" | "symbols"> {
  const none = { sections: [], symbols: { at: 0, count: 0, size: 18 } };
  if (bytes.length < 56) return none;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u16 = (at: number) => view.getUint16(at, true);
  const u32 = (at: number) => view.getUint32(at, true);
  let count = u16(2);
  let symbols = u32(8);
  let symbolCount = u32(12);
  let table = 20 + u16(16);
  let symbolSize = 18;
  if (u16(0) === 0 && count === 0xffff) {
    // A /bigobj object, or the short import record, which has no sections.
    if (u16(4) < 2) return none;
    [count, symbols, symbolCount, table, symbolSize] = [u32(44), u32(48), u32(52), 56, 20];
  } else if (u16(0) !== 0x8664) return none;
  const strings = symbols + symbolCount * symbolSize;
  const sections = Array.from({ length: count }, (_, i) => {
    const header = table + 40 * i;
    let name = text(bytes, header, header + 8).replace(/\0+$/, "");
    if (/^\/\d+$/.test(name)) name = zeroEnded(bytes, strings + Number(name.slice(1)));
    let relocations = u32(header + 24);
    let relocationCount = u16(header + 32);
    if (relocationCount === 0xffff && u32(header + 36) & 0x01000000) {
      relocationCount = u32(relocations) - 1;
      relocations += 10;
    }
    return { name, size: u32(header + 16), data: u32(header + 20), relocations, relocationCount, header };
  });
  return { sections, symbols: { at: symbols, count: symbolCount, size: symbolSize } };
}

/** Where the object defines a symbol, by its place in the symbol table; no section for one from another object. */
export function symbolAt({ view, sections, symbols }: Input, index: number): { section?: Section; value: number } {
  const at = symbols.at + index * symbols.size;
  // Unsigned: an object may have more than 32767 sections, and the few numbers with a meaning of their own are above.
  const number = symbols.size === 20 ? view.getInt32(at + 12, true) : view.getUint16(at + 12, true);
  const section = sections[number - 1];
  return { value: view.getUint32(at + 8, true), ...(section ? { section } : {}) };
}

/** The section that defines each symbol of an object; a label that several sections have tells none of them. */
export function definitions(input: Input): Map<string, Section> {
  const { bytes, view, symbols } = input;
  const found = new Map<string, Section>();
  const shared = new Set<string>();
  const strings = symbols.at + symbols.count * symbols.size;
  for (let i = 0; i < symbols.count; i++) {
    const at = symbols.at + i * symbols.size;
    const { section } = symbolAt(input, i);
    const extra = view.getUint8(at + symbols.size - 1);
    // A static symbol with a record behind it stands for the section itself.
    const isSection = view.getUint8(at + symbols.size - 2) === 3 && extra > 0;
    i += extra;
    if (!section || isSection) continue;
    const name = view.getUint32(at, true)
      ? text(bytes, at, at + 8).replace(/\0+$/, "")
      : zeroEnded(bytes, strings + view.getUint32(at + 4, true));
    if ((found.get(name) ?? section) !== section) shared.add(name);
    found.set(name, section);
  }
  for (const name of shared) found.delete(name);
  return found;
}

/** A name as /LLDMAP and an archive both spell it. */
export const objectKey = (path: string): string => path.split(/[\\/]/).at(-1)!.toLowerCase();

function* archiveMembers(bytes: Uint8Array): Generator<{ name: string; at: number; size: number }> {
  let names = 0;
  for (let at = 8; at + 60 <= bytes.length;) {
    const size = Number(text(bytes, at + 48, at + 58));
    const field = text(bytes, at, at + 16).trimEnd();
    const body = at + 60;
    if (field === "//") names = body;
    else if (/^\/\d+$/.test(field)) {
      const from = names + Number(field.slice(1));
      let to = from;
      while (bytes[to] !== 0 && bytes[to] !== 10) to++;
      yield { name: text(bytes, from, to).replace(/\/$/, ""), at: body, size };
    } else if (!field.startsWith("/")) yield { name: field.replace(/\/$/, ""), at: body, size };
    at = body + size + (size & 1);
  }
}

export function openObject(file: string, at: number, bytes: Uint8Array): Input {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return { file, at, bytes, view, ...readObject(bytes) };
}

/** The objects under `dir` whose names are in `wanted`, by {@link objectKey}. Several may share one. */
export function readInputs(dir: string, wanted: ReadonlySet<string>): Map<string, Input[]> {
  const found = new Map<string, Input[]>();
  const add = (name: string, file: string, at: number, bytes: Uint8Array) => {
    const key = objectKey(name);
    if (!wanted.has(key)) return;
    const input = openObject(file, at, bytes);
    const same = found.get(key);
    if (same) same.push(input);
    else found.set(key, [input]);
  };
  for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const file = join(entry.parentPath, entry.name);
    if (/\.(lib|rlib|a)$/i.test(entry.name)) {
      const bytes = new Uint8Array(readFileSync(file));
      if (text(bytes, 0, 8) !== "!<arch>\n") continue;
      for (const m of archiveMembers(bytes)) add(m.name, file, m.at, bytes.subarray(m.at, m.at + m.size));
    } else if (wanted.has(objectKey(entry.name))) {
      add(basename(file), file, 0, new Uint8Array(readFileSync(file)));
    }
  }
  return found;
}
