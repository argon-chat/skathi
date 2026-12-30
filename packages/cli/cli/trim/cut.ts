// Cuts parts out of a copy of a Windows host. Every byte that stays keeps its address, so the symbols of the whole host
// name the frames of a cut one. What the parts leave is listed in the table scripts/trim/table.ts made of that very
// host: a hole in the code becomes a section without file bytes, one in the read-only data the zero tail of the
// section before it, and what is too small for either is filled. The unwind records and relocations of what is gone go
// with it.

import { alignUp, PAGE, peChecksum, type SectionHeader } from "../image-sections";
import { DIRECTORIES, imagePe, type ImagePe } from "./pe";

export interface TrimPart {
  id: number;
  /** What `"keep"` and `"remove"` of sk.config.json call it. */
  name: string;
  /** What a message calls it. */
  shown: string;
  /** Every name the app's code can reach it by; `GPU*` stands for all that start so. */
  names: string[];
}

export interface TrimTable {
  format: 1;
  /** Of the host the addresses are in. */
  sha256: string;
  parts: TrimPart[];
  /** The address of the engine's table of removed features, a byte for each part's id. */
  removal: number;
  /** Ranges that leave when all parts of one set in `when` do: start and length in turn, ascending. */
  groups: { when: string[][]; ranges: number[] }[];
}

export const TRIM_FORMAT = 1;

/** Section headers a later step may add: a native image, its kernels and its unwind table ("publishSingleFile"). */
const SPARE_SECTIONS = 6;
/** The Windows loader takes 96. */
const MAX_SECTIONS = 96;
const SECTION_HEADER = 40;
const UNINITIALIZED_READ = 0x40000080;

interface Range {
  from: number;
  to: number;
}

/** The ranges `removed` leaves unused, ascending and joined where they touch. */
export function deadRanges(table: TrimTable, removed: ReadonlySet<string>): Range[] {
  const ranges: Range[] = [];
  for (const { when, ranges: list } of table.groups) {
    if (!when.some((set) => set.every((part) => removed.has(part)))) continue;
    for (let i = 0; i < list.length; i += 2) ranges.push({ from: list[i]!, to: list[i]! + list[i + 1]! });
  }
  ranges.sort((a, b) => a.from - b.from);
  const joined: Range[] = [];
  for (const range of ranges) {
    const last = joined.at(-1);
    if (last && range.from <= last.to) last.to = Math.max(last.to, range.to);
    else joined.push({ ...range });
  }
  return joined;
}

function insideOf(ranges: Range[]): (rva: number) => boolean {
  return (rva) => {
    let lo = 0;
    let hi = ranges.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (ranges[mid]!.from <= rva) lo = mid + 1;
      else hi = mid;
    }
    return lo > 0 && rva < ranges[lo - 1]!.to;
  };
}

/** The base relocations of `pe` without the ones `dead` holds, as a new table. */
function liveRelocations(pe: ImagePe, dead: (rva: number) => boolean): Uint8Array {
  const table = pe.directoryBytes(DIRECTORIES.relocation);
  if (!table) return new Uint8Array(0);
  const out = new Uint8Array(table.size);
  const view = new DataView(out.buffer);
  let size = 0;
  for (let at = table.at; at < table.at + table.size;) {
    const page = pe.u32(at);
    const block = pe.u32(at + 4);
    if (!block) break;
    const kept: number[] = [];
    for (let entry = at + 8; entry < at + block; entry += 2) {
      const value = pe.u16(entry);
      if (value >> 12 && !dead(page + (value & 0xfff))) kept.push(value);
    }
    if (kept.length % 2) kept.push(0);
    if (kept.length) {
      view.setUint32(size, page, true);
      view.setUint32(size + 4, 8 + 2 * kept.length, true);
      kept.forEach((value, i) => view.setUint16(size + 8 + 2 * i, value, true));
      size += 8 + 2 * kept.length;
    }
    at += block;
  }
  return out.subarray(0, size);
}

function liveUnwindRecords(pe: ImagePe, dead: (rva: number) => boolean): Uint8Array {
  const table = pe.directoryBytes(DIRECTORIES.exception);
  if (!table) return new Uint8Array(0);
  const out = new Uint8Array(table.size);
  let size = 0;
  for (let at = table.at; at + 12 <= table.at + table.size; at += 12) {
    if (dead(pe.u32(at))) continue;
    out.set(pe.bytes.subarray(at, at + 12), size);
    size += 12;
  }
  return out.subarray(0, size);
}

interface Piece {
  name: Uint8Array;
  address: number;
  virtualSize: number;
  data: Uint8Array;
  flags: number;
  /** Its bytes in the uncut file, for file offsets that must follow them. */
  source: number;
}

/** A copy of `host` without the parts of `table` that `removed` names. */
export function cutHost(
  host: Uint8Array,
  table: TrimTable,
  removed: readonly TrimPart[],
  embeddedScripts = 0,
): Uint8Array {
  if (table.format !== TRIM_FORMAT) throw new Error(`the host's trim table has format ${String(table.format)}`);
  const pe = imagePe(host.slice());
  if (pe.directory(4)?.size) throw new Error("the host is signed; a cut would break its signature");
  const dead = deadRanges(table, new Set(removed.map((part) => part.name)));
  const isDead = insideOf(dead);
  const relocations = liveRelocations(pe, isDead);
  const records = liveUnwindRecords(pe, isDead);

  const removal = pe.offset(table.removal);
  if (removal === null) throw new Error("the host's trim table points outside the host");
  for (const part of removed) pe.bytes[removal + part.id] = 1;

  const sectionOf = (rva: number) =>
    pe.list.findIndex((s) => rva >= s.virtualAddress && rva < s.virtualAddress + s.rawSize);
  const holes = new Map<number, Range[]>();
  const candidates: { section: number; hole: Range; cost: number }[] = [];
  for (const range of dead) {
    const section = sectionOf(range.from);
    const header = pe.list[section];
    if (!header || range.to > header.virtualAddress + header.rawSize)
      throw new Error("a range of the host's trim table lies outside its sections");
    const code = header.name === ".text";
    const at = header.rawOffset + range.from - header.virtualAddress;
    pe.bytes.fill(code ? 0xcc : 0, at, at + range.to - range.from);
    const hole = { from: alignUp(range.from, PAGE), to: Math.floor(range.to / PAGE) * PAGE };
    if (hole.to > hole.from) candidates.push({ section, hole, cost: code ? 2 : 1 });
  }
  const headerRoom = Math.floor((pe.list[0]!.virtualAddress - pe.table) / SECTION_HEADER);
  let budget = Math.min(MAX_SECTIONS, headerRoom) - SPARE_SECTIONS - 3 * embeddedScripts - pe.list.length;
  candidates.sort((a, b) => b.hole.to - b.hole.from - (a.hole.to - a.hole.from));
  for (const { section, hole, cost } of candidates) {
    if (cost > budget) continue;
    budget -= cost;
    const list = holes.get(section);
    if (list) list.push(hole);
    else holes.set(section, [hole]);
  }

  const pieces = pe.list.flatMap((s, i) => piecesOf(pe, s, holes.get(i) ?? [], { relocations, records }));
  // The loader wants each section to begin where the one before it ends.
  pieces.forEach((piece, i) => {
    const next = pieces[i + 1];
    if (next && alignUp(piece.virtualSize, PAGE) < next.address - piece.address)
      piece.virtualSize = next.address - piece.address;
  });
  const setSize = (index: number, size: number) => {
    const directory = pe.directory(index);
    if (directory?.size) pe.set32(directory.at + 4, size);
  };
  setSize(DIRECTORIES.relocation, relocations.length);
  setSize(DIRECTORIES.exception, records.length);
  return assemble(pe, pieces);
}

function piecesOf(
  pe: ImagePe,
  section: SectionHeader,
  holes: Range[],
  tables: { relocations: Uint8Array; records: Uint8Array },
): Piece[] {
  const name = pe.bytes.slice(section.at, section.at + 8);
  const flags = pe.u32(section.at + 36);
  const { virtualAddress: address, rawOffset, rawSize } = section;
  const piece = (from: number, to: number, end: number): Piece => ({
    name,
    address: from,
    virtualSize: end - from,
    data: pe.bytes.subarray(rawOffset + from - address, rawOffset + to - address),
    flags,
    source: rawOffset + from - address,
  });
  const holds = (index: number) => pe.directory(index)?.address === address;
  if (holds(DIRECTORIES.relocation) || holds(DIRECTORIES.exception)) {
    const data = holds(DIRECTORIES.relocation) ? tables.relocations : tables.records;
    return [{ name, address, virtualSize: Math.max(data.length, 1), data, flags, source: rawOffset }];
  }
  const end = address + Math.max(section.virtualSize, 1);
  if (!holes.length) return [{ ...piece(address, address + rawSize, end), virtualSize: section.virtualSize }];
  const pieces: Piece[] = [];
  let at = address;
  for (const hole of holes.sort((a, b) => a.from - b.from)) {
    if (section.name === ".text") {
      if (hole.from > at) pieces.push(piece(at, hole.from, hole.from));
      pieces.push({
        name: new TextEncoder().encode(".trimmed"),
        address: hole.from,
        virtualSize: hole.to - hole.from,
        data: new Uint8Array(0),
        flags: UNINITIALIZED_READ,
        source: -1,
      });
    } else if (hole.from > at) pieces.push(piece(at, hole.from, hole.to));
    else throw new Error("the host's read-only data begins with a part that was cut");
    at = hole.to;
  }
  if (at < end) pieces.push(piece(at, address + rawSize, end));
  return pieces;
}

function assemble(pe: ImagePe, pieces: Piece[]): Uint8Array {
  const file = pe.fileAlignment;
  const headers = alignUp(pe.table + SECTION_HEADER * pieces.length, file);
  if (headers > pieces[0]!.address) throw new Error("the cut host needs more section headers than fit");
  const out = new Uint8Array(headers + pieces.reduce((n, p) => n + alignUp(p.data.length, file), 0));
  out.set(pe.bytes.subarray(0, pe.table));
  const view = new DataView(out.buffer);
  const moved: { from: number; to: number; by: number }[] = [];
  let at = headers;
  let code = 0;
  let data = 0;
  pieces.forEach((p, i) => {
    const header = pe.table + SECTION_HEADER * i;
    const raw = alignUp(p.data.length, file);
    out.set(p.name, header);
    view.setUint32(header + 8, p.virtualSize, true);
    view.setUint32(header + 12, p.address, true);
    view.setUint32(header + 16, raw, true);
    view.setUint32(header + 20, raw ? at : 0, true);
    view.setUint32(header + 36, p.flags, true);
    out.set(p.data, at);
    if (raw) moved.push({ from: p.source, to: p.source + p.data.length, by: at - p.source });
    if (p.flags & 0x20) code += raw;
    else data += raw;
    at += raw;
  });
  view.setUint16(pe.coff + 2, pieces.length, true);
  view.setUint32(pe.optional + 4, code, true);
  view.setUint32(pe.optional + 8, data, true);
  view.setUint32(pe.optional + 60, headers, true);
  const last = pieces.at(-1)!;
  view.setUint32(pe.optional + 56, alignUp(last.address + last.virtualSize, PAGE), true);
  // The debug directory names its data by file offset too.
  const debug = pe.directoryBytes(DIRECTORIES.debug);
  if (debug) {
    const shift = (offset: number) => moved.find((m) => offset >= m.from && offset < m.to)?.by;
    const by = shift(debug.at);
    if (by === undefined) throw new Error("the cut took the host's debug directory");
    for (let entry = debug.at; entry < debug.at + debug.size; entry += 28) {
      const raw = pe.u32(entry + 24);
      if (raw) view.setUint32(entry + by + 24, raw + (shift(raw) ?? 0), true);
    }
  }
  const checksum = pe.optional + 64;
  view.setUint32(checksum, 0, true);
  view.setUint32(checksum, peChecksum(out, checksum), true);
  return out;
}
