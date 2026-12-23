// What of a linked host only the guards of its parts reach (redjs/src/trim.rs), read from the link itself: the nodes are
// the input sections of /LLDMAP, an edge is a relocation. Its offset and type come from the input object, its target
// from the linked image, so no symbol is resolved a second time.

import { imagePe, type ImagePe } from "../../packages/cli/cli/trim/pe";
import { objectKey, readInputs, readMap, type Chunk, type Input, type Section } from "./coff";

export interface Graph {
  pe: ImagePe;
  chunks: Chunk[];
  /** The object a chunk came from; absent for what the linker made. */
  origins: ({ input: Input; section: Section } | undefined)[];
  /** `next[first[i]..first[i + 1]]` are the chunks that chunk `i` refers to. */
  first: Int32Array;
  next: Int32Array;
  roots: number[];
  /** The part whose guard a chunk is, or 0. */
  guards: Uint16Array;
}

class Ints {
  data = new Int32Array(1 << 20);
  length = 0;
  push(value: number) {
    if (this.length === this.data.length) {
      const more = new Int32Array(this.data.length * 2);
      more.set(this.data);
      this.data = more;
    }
    this.data[this.length++] = value;
  }
}

/** The bytes behind the address field that a REL32 relocation of each type counts from. */
const REL32: Readonly<Record<number, number>> = { 4: 0, 5: 1, 6: 2, 7: 3, 8: 4, 9: 5 };
const ADDR64 = 1;
const ADDR32NB = 3;

/** Whether `section` of `input` became the bytes at `at` of the image, the fields the linker filled in aside. */
function became(input: Input, section: Section, image: Uint8Array, at: number): boolean {
  const { bytes, view } = input;
  const filled = new Set<number>();
  for (let r = 0; r < section.relocationCount; r++) {
    const from = section.relocations + 10 * r;
    const field = view.getUint32(from, true);
    const width = view.getUint16(from + 8, true) === ADDR64 ? 8 : 4;
    for (let k = 0; k < width; k++) filled.add(field + k);
  }
  for (let k = 0; k < section.size; k++) {
    if (bytes[section.data + k] !== image[at + k] && !filled.has(k)) return false;
  }
  return true;
}

function originsOf(chunks: Chunk[], inputs: Map<string, Input[]>, pe: ImagePe): Graph["origins"] {
  const origins: Graph["origins"] = Array.from({ length: chunks.length });
  const objects = new Map<string, number[]>();
  chunks.forEach((c, i) => {
    const same = objects.get(c.object);
    if (same) same.push(i);
    else objects.set(c.object, [i]);
  });
  const key = (name: string, size: number) => `${size} ${name}`;
  for (const [object, own] of objects) {
    const wanted = new Map<string, number[]>();
    for (const i of own) {
      const k = key(chunks[i]!.section, chunks[i]!.size);
      const same = wanted.get(k);
      if (same) same.push(i);
      else wanted.set(k, [i]);
    }
    // Objects of several archives share a name: the right one has the most of the sections.
    let best: { score: number; input: Input; have: Map<string, Section[]> } | undefined;
    for (const input of inputs.get(objectKey(object)) ?? []) {
      const have = Map.groupBy(input.sections, (s) => key(s.name, s.size));
      let score = 0;
      for (const [k, list] of wanted) score += Math.min(list.length, have.get(k)?.length ?? 0);
      if (!best || score > best.score) best = { score, input, have };
    }
    if (!best) continue;
    for (const [k, list] of wanted) {
      const candidates = best.have.get(k);
      if (!candidates) continue;
      let used = 0;
      for (const i of list) {
        const at = pe.offset(chunks[i]!.rva);
        let hit = candidates.length === 1 || at === null ? candidates[used % candidates.length] : undefined;
        for (let step = 0; !hit && step < candidates.length; step++) {
          const section = candidates[(used + step) % candidates.length]!;
          if (became(best.input, section, pe.bytes, at!)) {
            hit = section;
            used += step;
          }
        }
        used++;
        if (hit) origins[i] = { input: best.input, section: hit };
      }
    }
  }
  return origins;
}

/** Sections the loader, the C runtime or the engine reads without a relocation to them. */
const ROOT_SECTIONS = /^(\.CRT|\.tls|\.bunaot|\.rsrc|\.fptable|_RDATA|\.00cfg|\.edata|\.idata|__DATA)/;
const GUARD = /^redjs::trim::part_body::<(\d+)/;

export function readGraph(exe: Uint8Array, map: string, inputs: string): Graph {
  const pe = imagePe(exe);
  const chunks = readMap(map);
  const origins = originsOf(chunks, readInputs(inputs, new Set(chunks.map((c) => objectKey(c.object)))), pe);
  const starts = Float64Array.from(chunks, (c) => c.rva);
  /** The chunk an address is in; an end label belongs to the chunk it ends. */
  const chunkAt = (rva: number): number => {
    let lo = 0;
    let hi = starts.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (starts[mid]! <= rva) lo = mid + 1;
      else hi = mid;
    }
    return lo - 1;
  };

  const from = new Ints();
  const to = new Ints();
  const edge = (a: number, b: number) => {
    if (a === b || b < 0) return;
    from.push(a);
    to.push(b);
  };
  const image = pe.view;
  const isUnwindRecord = (i: number) => chunks[i]!.section.startsWith(".pdata");
  let bytes = 0;
  let known = 0;
  chunks.forEach((chunk, i) => {
    if (chunk.section) bytes += chunk.size;
    const origin = origins[i];
    if (!origin) return;
    known += chunk.size;
    const at = pe.offset(chunk.rva);
    if (at === null || isUnwindRecord(i)) return;
    const { input, section } = origin;
    for (let r = 0; r < section.relocationCount; r++) {
      const record = section.relocations + 10 * r;
      const field = input.view.getUint32(record, true);
      const type = input.view.getUint16(record + 8, true);
      if (field >= chunk.size) continue;
      const after = REL32[type];
      if (after !== undefined) edge(i, chunkAt(chunk.rva + field + 4 + after + image.getInt32(at + field, true)));
      else if (type === ADDR32NB) edge(i, chunkAt(image.getUint32(at + field, true)));
      else if (type === ADDR64) edge(i, chunkAt(Number(image.getBigUint64(at + field, true) - pe.base)));
    }
  });
  if (known < bytes * 0.98)
    throw new Error(`only ${known} of ${bytes} linked bytes were found in the link's inputs, ${inputs}`);
  // The linker sorts the unwind records after the layout, so they are read from the image.
  for (const { start, info } of pe.unwindRecords()) edge(chunkAt(start), chunkAt(info));

  const roots = new Set([chunkAt(pe.entry), ...pe.exports().map(chunkAt)]);
  const guards = new Uint16Array(chunks.length);
  chunks.forEach((chunk, i) => {
    if (ROOT_SECTIONS.test(chunk.section) || ROOT_SECTIONS.test(chunk.out)) roots.add(i);
    for (const symbol of chunk.symbols) {
      if (symbol === "_load_config_used") roots.add(i);
      const part = Number(GUARD.exec(symbol)?.[1] ?? 0);
      if (part && guards[i] && guards[i] !== part)
        throw new Error(`the guards of parts ${guards[i]} and ${part} were folded into one function`);
      if (part) guards[i] = part;
    }
  });

  const first = new Int32Array(chunks.length + 1);
  for (let e = 0; e < from.length; e++) first[from.data[e]! + 1]!++;
  for (let i = 0; i < chunks.length; i++) first[i + 1]! += first[i]!;
  const next = new Int32Array(from.length);
  const fill = first.slice();
  for (let e = 0; e < from.length; e++) next[fill[from.data[e]!]!++] = to.data[e]!;
  return { pe, chunks, origins, first, next, roots: [...roots], guards };
}

/** The chunks left when the parts in `removed` are cut: nothing enters their guards. */
function reach(g: Graph, roots: Iterable<number>, removed: ReadonlySet<number>): Uint8Array {
  const seen = new Uint8Array(g.chunks.length);
  const stack: number[] = [];
  const enter = (i: number) => {
    if (seen[i] || removed.has(g.guards[i]!)) return;
    seen[i] = 1;
    stack.push(i);
  };
  for (const r of roots) enter(r);
  while (stack.length) {
    const i = stack.pop()!;
    for (let e = g.first[i]!; e < g.first[i + 1]!; e++) enter(g.next[e]!);
  }
  return seen;
}

/** Chunks that leave together: when every part of one of the sets in `when` is cut. */
export interface Group {
  when: number[][];
  chunks: number[];
}

export function groupsOf(g: Graph, parts: readonly number[]): Group[] {
  // One walk for each set of parts, so this is for a handful of them.
  if (parts.length > 8) throw new Error(`${parts.length} parts are more than this walk is made for`);
  const sets = Array.from({ length: (1 << parts.length) - 1 }, (_, i) => parts.filter((_, k) => ((i + 1) >> k) & 1));
  sets.sort((a, b) => a.length - b.length);
  // What no root reaches is not proven dead: something this graph does not show may keep it, and what it refers to.
  const whole = reach(g, g.roots, new Set());
  const roots = [...g.roots];
  for (let i = 0; i < whole.length; i++) if (!whole[i]) roots.push(i);
  const left = sets.map((set) => ({ set, live: reach(g, roots, new Set(set)) }));
  const groups = new Map<string, Group>();
  for (let i = 0; i < whole.length; i++) {
    const { size, out } = g.chunks[i]!;
    if (!size || (out !== ".text" && out !== ".rdata")) continue;
    const when: number[][] = [];
    for (const { set, live } of left) {
      if (!live[i] && !when.some((smaller) => smaller.every((p) => set.includes(p)))) when.push(set);
    }
    if (!when.length) continue;
    const key = JSON.stringify(when);
    const group = groups.get(key);
    if (group) group.chunks.push(i);
    else groups.set(key, { when, chunks: [i] });
  }
  return [...groups.values()].sort(
    (a, b) => a.when.length - b.when.length || a.when[0]!.length - b.when[0]!.length || a.when[0]![0]! - b.when[0]![0]!,
  );
}
