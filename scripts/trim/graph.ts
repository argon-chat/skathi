// What of a linked host only the guards of its parts reach (redjs/src/trim.rs), read from the link itself: the nodes are
// the input sections of /LLDMAP, an edge is a relocation. Its offset and type come from the input object, its target
// from the linked image, so no symbol is resolved a second time.

import { imagePe, type ImagePe } from "../../packages/cli/cli/trim/pe";
import { definitions, objectKey, readInputs, readMap, symbolAt, type Chunk, type Input, type Section } from "./coff";

export interface Origin {
  input: Input;
  section: Section;
}

export interface Graph {
  pe: ImagePe;
  chunks: Chunk[];
  /** The input section a chunk was; several when they cannot be told apart, none for what the linker made. */
  origins: Origin[][];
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
/** ABSOLUTE, SECTION, SECREL: no address, or a place in thread storage, which is a root. */
const NO_ADDRESS = new Set([0, 10, 11]);

interface Reference {
  /** The address of the symbol. */
  to: number;
  /** Its place in the object's symbol table. */
  symbol: number;
}

/**
 * The symbols that a linked section refers to; `at` is its place in the image. What the object's own
 * field holds is taken off: a distance counted from elsewhere (an instruction with an immediate behind the address, an
 * entry of a relative table) leads past the symbol, often into another section.
 */
export function* references(
  { rva, size }: Pick<Chunk, "rva" | "size">,
  { view: object }: Pick<Input, "view">,
  section: Pick<Section, "data" | "relocations" | "relocationCount">,
  image: DataView,
  at: number,
  base: bigint,
): Generator<Reference> {
  for (let r = 0; r < section.relocationCount; r++) {
    const record = section.relocations + 10 * r;
    const field = object.getUint32(record, true);
    const type = object.getUint16(record + 8, true);
    if (NO_ADDRESS.has(type) || field >= size) continue;
    const symbol = object.getUint32(record + 4, true);
    const own = section.data + field;
    const after = REL32[type];
    if (after !== undefined)
      yield { to: rva + field + 4 + after + image.getInt32(at + field, true) - object.getInt32(own, true), symbol };
    else if (type === ADDR32NB) yield { to: image.getUint32(at + field, true) - object.getInt32(own, true), symbol };
    else if (type === ADDR64)
      yield { to: Number(image.getBigUint64(at + field, true) - base - object.getBigInt64(own, true)), symbol };
    else throw new Error(`a relocation of type ${type}, which scripts/trim/graph.ts does not read`);
  }
}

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

/** Without contents of an object, or unwind records, which the linker sorts and the graph reads from the image. */
const NOT_READ = /^\.(?:bss|rsrc|pdata)/;

/**
 * Finds the input section of each chunk by the name of a symbol in it. Several sections of an object can have the same
 * bytes and differ in what they refer to. One without a symbol, such as a jump table, is told by the sections of its
 * object that it refers to, or gets every section it may be.
 */
export function originsOf(
  chunks: Chunk[],
  inputs: Map<string, Input[]>,
  pe: Pick<ImagePe, "offset" | "bytes" | "view" | "base">,
): Origin[][] {
  const origins: Origin[][] = Array.from({ length: chunks.length }, () => []);
  const objects = Map.groupBy(chunks.keys(), (i) => chunks[i]!.object);
  const key = (name: string, size: number) => `${size} ${name}`;
  for (const [object, own] of objects) {
    // Objects of several archives can share a name.
    const files = (inputs.get(objectKey(object)) ?? []).map((input) => ({
      input,
      defined: definitions(input),
      alike: Map.groupBy(input.sections, (s) => key(s.name, s.size)),
    }));
    /** Where the sections of the object went. */
    const placed = new Map<Section, number>();
    const nameless: number[] = [];
    for (const i of own) {
      const { rva, section: name, size, symbols } = chunks[i]!;
      const at = pe.offset(rva);
      const named = files.flatMap(({ input, defined }) => {
        const section = symbols.map((s) => defined.get(s)).find((s) => s?.name === name && s.size === size);
        return section ? [{ input, section }] : [];
      });
      const same = at === null ? named : named.filter(({ input, section }) => became(input, section, pe.bytes, at));
      // The linker writes into _tls_used itself.
      const origin = same[0] ?? (named.length === 1 ? named[0] : undefined);
      if (origin) {
        origins[i] = [origin];
        placed.set(origin.section, rva);
      } else if (!NOT_READ.test(name)) nameless.push(i);
    }
    for (const i of nameless) {
      const chunk = chunks[i]!;
      const at = pe.offset(chunk.rva);
      const alike = files.flatMap(({ input, alike }) =>
        (alike.get(key(chunk.section, chunk.size)) ?? [])
          .filter((section) => !placed.has(section) && (at === null || became(input, section, pe.bytes, at)))
          .map((section) => ({ input, section })),
      );
      if (at === null || alike.length < 2) {
        origins[i] = alike;
        continue;
      }
      const sure: Origin[] = [];
      const possible: Origin[] = [];
      for (const origin of alike) {
        let [right, wrong] = [0, 0];
        for (const { to, symbol } of references(chunk, origin.input, origin.section, pe.view, at, pe.base)) {
          const { section, value } = symbolAt(origin.input, symbol);
          const start = section && placed.get(section);
          if (start === to - value) right++;
          else if (start !== undefined) wrong++;
        }
        if (!wrong) (right ? sure : possible).push(origin);
      }
      origins[i] = sure.length ? sure : possible;
    }
  }
  return origins;
}

/** Sections the loader, the C runtime or the engine reads without a relocation to them. */
const ROOT_SECTIONS = /^(\.CRT|\.tls|\.bunaot|\.rsrc|\.fptable|_RDATA|\.00cfg|\.edata|\.idata|__DATA)/;
/** `redjs::trim::part_body::<128, …>`, mangled: the number is hexadecimal. */
const GUARD = /^_R\w*5redjs4trim9part_bodyKt([0-9a-f]+)_/;
/** What a guard's section holds beside it: its cleanup on a panic. */
const GUARD_CLEANUP = /^\?\w+\$\d+@\?\d+\?_R\w*5redjs4trim9part_body/;

/** The part whose guard the section of these symbols is, or 0. */
export function guardOf(symbols: readonly string[]): number {
  const [part = 0, ...more] = new Set(
    symbols.flatMap((s) => (GUARD.test(s) ? [parseInt(GUARD.exec(s)![1]!, 16)] : [])),
  );
  if (more.length)
    throw new Error(`the guards of parts ${[part, ...more].join(" and ")} were folded into one function`);
  const other = part && symbols.find((s) => !GUARD.test(s) && !GUARD_CLEANUP.test(s));
  if (other) throw new Error(`the guard of part ${part} was folded with ${other}, which a cut would remove with it`);
  return part;
}

export function readGraph(exe: Uint8Array, map: string, inputs: string): Graph {
  const pe = imagePe(exe);
  const chunks = readMap(map);
  const origins = originsOf(chunks, readInputs(inputs, new Set(chunks.map((c) => objectKey(c.object)))), pe);
  const starts = Float64Array.from(chunks, (c) => c.rva);
  /** The chunk an address is in. */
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
  chunks.forEach((chunk, i) => {
    const from = origins[i]!;
    if (!from.length) {
      if (!chunk.section || !chunk.size || NOT_READ.test(chunk.section)) return;
      throw new Error(
        `what ${chunk.section} of ${chunk.object} (${chunk.symbols[0] ?? "no symbol"}) refers to is not known: ` +
          `no object in ${inputs} has these bytes`,
      );
    }
    const at = pe.offset(chunk.rva);
    if (at === null || NOT_READ.test(chunk.section)) return;
    const targets = new Set(
      from.flatMap(({ input, section }) =>
        [...references(chunk, input, section, pe.view, at, pe.base)].map(({ to }) => to),
      ),
    );
    for (const target of targets) edge(i, chunkAt(target));
  });
  // The linker sorts the unwind records after the layout, so they are read from the image.
  for (const { start, info } of pe.unwindRecords()) edge(chunkAt(start), chunkAt(info));

  const roots = new Set([chunkAt(pe.entry), ...pe.exports().map(chunkAt)]);
  const guards = new Uint16Array(chunks.length);
  chunks.forEach((chunk, i) => {
    if (ROOT_SECTIONS.test(chunk.section) || ROOT_SECTIONS.test(chunk.out)) roots.add(i);
    if (chunk.symbols.includes("_load_config_used")) roots.add(i);
    guards[i] = guardOf(chunk.symbols);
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
