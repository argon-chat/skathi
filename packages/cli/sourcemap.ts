// Source map composition for the production bundle: the bundler's map, the compilers' maps behind it, and the text
// rewrites around it (header lines, CSS pushes, ASCII escaping), folded into one map of the shipped file.

import { debugIdOf } from "./debug-id";

export interface RawSourceMap {
  version: 3;
  file?: string;
  sources: (string | null)[];
  sourcesContent?: (string | null)[];
  names?: string[];
  mappings: string;
  [key: string]: unknown;
}

/** `[column]` or `[column, source, line, column, name?]`, all zero-based and absolute. */
export type Segment = [number] | [number, number, number, number] | [number, number, number, number, number];

export interface Position {
  line: number;
  column: number;
}

export interface Origin extends Position {
  /** Absolute path of the original file. */
  source: string;
}

/** A position in one text to where it came from, or null when nothing there maps. */
export type Mapper<T extends Position = Origin> = (line: number, column: number) => T | null;

/** Replace `[start, end)` of the input with `text`. */
export interface Edit {
  start: number;
  end: number;
  text: string;
}

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_VALUE = new Int8Array(128).fill(-1);
for (let i = 0; i < B64.length; i++) B64_VALUE[B64.charCodeAt(i)] = i;

export function decodeMappings(mappings: string): Segment[][] {
  const lines: Segment[][] = [];
  let line: Segment[] = [];
  const state = [0, 0, 0, 0, 0];
  let field = 0;
  let fields: number[] = [];
  let value = 0;
  let shift = 0;
  const endSegment = () => {
    if (field === 0) return;
    if (field === 1 || field === 4 || field === 5) line.push(fields.slice(0, field) as Segment);
    fields = [];
    field = 0;
  };
  for (let i = 0; i <= mappings.length; i++) {
    const c = i < mappings.length ? mappings.charCodeAt(i) : 59;
    if (c === 59 || c === 44) {
      endSegment();
      if (c === 59) {
        lines.push(line);
        line = [];
        state[0] = 0;
      }
      continue;
    }
    const digit = c < 128 ? B64_VALUE[c]! : -1;
    if (digit < 0) throw new Error(`a source map's mappings hold ${JSON.stringify(mappings[i])}, which is not base64`);
    value += (digit & 31) << shift;
    if (digit & 32) {
      shift += 5;
      continue;
    }
    const delta = value & 1 ? -(value >>> 1) : value >>> 1;
    value = 0;
    shift = 0;
    if (field < 5) {
      state[field]! += delta;
      fields.push(state[field]!);
    }
    field++;
  }
  return lines;
}

function vlq(n: number): string {
  let v = n < 0 ? (-n << 1) | 1 : n << 1;
  let out = "";
  do {
    let digit = v & 31;
    v >>>= 5;
    if (v) digit |= 32;
    out += B64[digit];
  } while (v);
  return out;
}

export function encodeMappings(lines: readonly (readonly Segment[])[]): string {
  const out: string[] = [];
  const state = [0, 0, 0, 0, 0];
  for (const line of lines) {
    state[0] = 0;
    const parts: string[] = [];
    for (const seg of line) {
      let s = "";
      for (let f = 0; f < seg.length; f++) {
        s += vlq(seg[f]! - state[f]!);
        state[f] = seg[f]!;
      }
      parts.push(s);
    }
    out.push(parts.join(","));
  }
  return out.join(";");
}

export class LineIndex {
  readonly starts: number[] = [0];
  constructor(readonly text: string) {
    for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) this.starts.push(i + 1);
  }
  offset(line: number, column: number): number | null {
    const start = this.starts[line];
    return start === undefined ? null : start + column;
  }
  position(offset: number): Position {
    const line = upperBound(this.starts, offset) - 1;
    return { line, column: offset - this.starts[line]! };
  }
}

/** The number of items in sorted `list` that are `<= value`. */
function upperBound(list: readonly number[], value: number): number {
  let lo = 0;
  let hi = list.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (list[mid]! <= value) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

function lowerBound(list: readonly number[], value: number): number {
  let lo = 0;
  let hi = list.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (list[mid]! < value) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** Applies non-overlapping edits given in input order. */
export function applyEdits(code: string, edits: readonly Edit[]): string {
  const out: string[] = [];
  let from = 0;
  for (const e of edits) {
    out.push(code.slice(from, e.start), e.text);
    from = e.end;
  }
  out.push(code.slice(from));
  return out.join("");
}

/** Where an input offset lands after `edits`; an offset inside a replaced range lands on the replacement's start. */
export function editForward(edits: readonly Edit[]): (offset: number) => number {
  const starts = edits.map((e) => e.start);
  const before: number[] = [];
  let delta = 0;
  for (const e of edits) {
    before.push(delta);
    delta += e.text.length - (e.end - e.start);
  }
  return (offset) => {
    const k = upperBound(starts, offset) - 1;
    if (k < 0) return offset;
    const e = edits[k]!;
    if (offset < e.end) return e.start + before[k]!;
    return offset + before[k]! + e.text.length - (e.end - e.start);
  };
}

/** Looks up the segment at or before a generated position on the same line, as browsers and Sentry do. */
export function mapperOf(map: RawSourceMap, sourcePath: (source: string | null, index: number) => string): Mapper {
  const lines = decodeMappings(map.mappings);
  const paths = map.sources.map((s, i) => sourcePath(s, i));
  return (line, column) => {
    const segs = lines[line];
    if (!segs?.length) return null;
    let lo = 0;
    let hi = segs.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (segs[mid]![0] <= column) lo = mid + 1;
      else hi = mid;
    }
    const seg = segs[lo - 1];
    if (!seg || seg.length < 4) return null;
    const source = paths[seg[1]!];
    return source === undefined ? null : { source, line: seg[2]!, column: seg[3]! };
  };
}

const TOKEN = /[\w$\u0080-\uffff]+|\S/g;
const GRAM = 4;
const RESYNC_LIMIT = 1 << 16;

function undoEdits(before: string, edits: readonly Edit[]) {
  let delta = 0;
  return editForward(
    edits.map((e) => {
      const start = e.start + delta;
      delta += e.text.length - (e.end - e.start);
      return { start, end: start + e.text.length, text: before.slice(e.start, e.end) };
    }),
  );
}

/** A Vite transform must return a map or the bundler can drop the whole module's positions. */
export function rewriteMap(file: string, before: string, after: string, edits?: readonly Edit[]) {
  const back = edits ? undoEdits(before, edits) : alignTokens(before, after);
  const source = new LineIndex(before);
  const code = new LineIndex(after);
  const lines: Segment[][] = code.starts.map(() => []);
  for (const token of after.matchAll(TOKEN)) {
    const offset = back(token.index);
    if (offset === null) continue;
    const at = code.position(token.index);
    const original = source.position(offset);
    lines[at.line]!.push([at.column, 0, original.line, original.column]);
  }
  return { version: 3 as const, names: [], sources: [file], sourcesContent: [before], mappings: encodeMappings(lines) };
}

/**
 * Maps positions in `after` back to `before`, for a rewrite that kept most of the code's tokens: a module whose
 * imports or `this` were rewritten, TypeScript stripped of its types, a template URL fixed up. Tokens are matched
 * in order, ignoring whitespace; past a change the walk resyncs on the nearest run of a few equal tokens.
 */
export function alignment(before: string, after: string, edits?: readonly Edit[]): Mapper<Position> {
  if (before === after) return (line, column) => ({ line, column });
  let lookup: ((offset: number) => number | null) | null = null;
  const beforeLines = new LineIndex(before);
  const afterLines = new LineIndex(after);
  return (line, column) => {
    lookup ??= edits ? undoEdits(before, edits) : alignTokens(before, after);
    const offset = afterLines.offset(line, column);
    const at = offset === null ? null : lookup(offset);
    return at === null ? null : beforeLines.position(at);
  };
}

function tokenize(text: string): { starts: number[]; keys: string[] } {
  const starts: number[] = [];
  const keys: string[] = [];
  for (const m of text.matchAll(TOKEN)) {
    starts.push(m.index);
    keys.push(m[0]);
  }
  return { starts, keys };
}

function alignTokens(before: string, after: string): (offset: number) => number | null {
  const a = tokenize(before);
  const b = tokenize(after);
  const afterStarts: number[] = [];
  const beforeStarts: number[] = [];
  const lengths: number[] = [];
  let grams: Map<string, number[]> | null = null;
  const gram = (keys: string[], at: number) => keys.slice(at, at + GRAM).join("\0");
  const resync = (i: number, j: number): [number, number] | null => {
    if (!grams) {
      grams = new Map();
      for (let k = 0; k + GRAM <= a.keys.length; k++) {
        const key = gram(a.keys, k);
        const list = grams.get(key);
        if (list) list.push(k);
        else grams.set(key, [k]);
      }
    }
    let best = Infinity;
    let found: [number, number] | null = null;
    for (let d = 0; d < RESYNC_LIMIT && d < best && j + d + GRAM <= b.keys.length; d++) {
      const list = grams.get(gram(b.keys, j + d));
      if (!list) continue;
      const at = lowerBound(list, i);
      if (at === list.length) continue;
      const cost = list[at]! - i + d;
      if (cost < best) {
        best = cost;
        found = [list[at]!, j + d];
      }
    }
    return found;
  };
  let i = 0;
  let j = 0;
  while (i < a.keys.length && j < b.keys.length) {
    if (a.keys[i] === b.keys[j]) {
      afterStarts.push(b.starts[j]!);
      beforeStarts.push(a.starts[i]!);
      lengths.push(b.keys[j]!.length);
      i++;
      j++;
      continue;
    }
    const next = resync(i, j);
    if (!next) break;
    [i, j] = next;
  }
  return (offset) => {
    const k = upperBound(afterStarts, offset) - 1;
    if (k < 0) return null;
    const into = offset - afterStarts[k]!;
    return beforeStarts[k]! + (into < lengths[k]! ? into : 0);
  };
}

/** `outer` re-pointed through `inner`: each segment's original position looked up again. */
export function remap(
  outer: RawSourceMap,
  inner: Mapper,
  sourcesContent: (path: string) => string | null,
): RawSourceMap {
  const sources: string[] = [];
  const index = new Map<string, number>();
  const lines = decodeMappings(outer.mappings).map((segs) => {
    const out: Segment[] = [];
    for (const seg of segs) {
      if (seg.length < 4) continue;
      const origin = inner(seg[2]!, seg[3]!);
      if (!origin) continue;
      let s = index.get(origin.source);
      if (s === undefined) {
        s = sources.push(origin.source) - 1;
        index.set(origin.source, s);
      }
      out.push([seg[0], s, origin.line, origin.column]);
    }
    return out;
  });
  return {
    version: 3,
    sources,
    sourcesContent: sources.map(sourcesContent),
    names: [],
    mappings: encodeMappings(lines),
  };
}

export interface BundleMapOptions {
  /** The bundler's map of `code`. */
  map: RawSourceMap;
  code: string;
  /** Characters put before `code` before the first edit step. */
  prefix: number;
  /** Edit lists applied in order to the prefixed code. */
  steps: readonly (readonly Edit[])[];
  output: string;
  file: string;
  /** The absolute path of a source of `map`, or null to keep its name as is. */
  sourcePath: (source: string, index: number) => string | null;
  /** How a module's compiled text maps back to its file, for the sources a plugin compiled. */
  modules?: ReadonlyMap<string, Mapper>;
  /** The name a path is given in the composed map. */
  sourceName: (path: string) => string;
  readSource: (path: string) => string | null;
}

/** The bundler's map carried through the rewrites after it and the compilers before it. */
export function composeBundleMap(o: BundleMapOptions): RawSourceMap {
  const codeLines = new LineIndex(o.code);
  const outLines = new LineIndex(o.output);
  const forward = o.steps.filter((s) => s.length).map(editForward);
  const keys = o.map.sources.map((s, i) => (s === null ? null : (o.sourcePath(s, i) ?? s)));
  const sources: string[] = [];
  const contents: (string | null)[] = [];
  const sourceIndex = new Map<string, number>();
  const sourceOf = (key: string, content: () => string | null) => {
    let s = sourceIndex.get(key);
    if (s === undefined) {
      s = sources.push(key) - 1;
      contents.push(content());
      sourceIndex.set(key, s);
    }
    return s;
  };
  const names = o.map.names ?? [];
  const nameIndex = new Map<string, number>();
  const outNames: string[] = [];
  const nameOf = (n: number) => {
    const name = names[n]!;
    let k = nameIndex.get(name);
    if (k === undefined) {
      k = outNames.push(name) - 1;
      nameIndex.set(name, k);
    }
    return k;
  };
  const out: Segment[][] = [];
  const lines = decodeMappings(o.map.mappings);
  for (let line = 0; line < lines.length; line++) {
    for (const seg of lines[line]!) {
      if (seg.length < 4) continue;
      const at = codeLines.offset(line, seg[0]);
      if (at === null) continue;
      let offset = at + o.prefix;
      for (const f of forward) offset = f(offset);
      const gen = outLines.position(offset);
      const key = keys[seg[1]!];
      if (key == null) continue;
      const mapper = o.modules?.get(key);
      let target: Segment;
      if (mapper) {
        const origin = mapper(seg[2]!, seg[3]!);
        if (!origin) continue;
        const s = sourceOf(origin.source, () => o.readSource(origin.source));
        target = [gen.column, s, origin.line, origin.column];
      } else {
        const s = sourceOf(key, () => o.map.sourcesContent?.[seg[1]!] ?? o.readSource(key));
        target = [gen.column, s, seg[2]!, seg[3]!];
      }
      if (seg.length === 5) target.push(nameOf(seg[4]));
      (out[gen.line] ??= []).push(target);
    }
  }
  const encoded: Segment[][] = [];
  for (let line = 0; line < outLines.starts.length; line++) {
    const segs = (out[line] ?? []).sort((x, y) => x[0] - y[0]);
    encoded.push(segs.filter((seg, k) => k === 0 || seg[0] !== segs[k - 1]![0]));
  }
  while (encoded.length && !encoded[encoded.length - 1]!.length) encoded.pop();
  return {
    version: 3,
    file: o.file,
    sources: sources.map((s) => (isPath(s) ? o.sourceName(s) : s)),
    sourcesContent: contents,
    names: outNames,
    mappings: encodeMappings(encoded),
  };
}

const isPath = (s: string) => /^(?:[A-Za-z]:[\\/]|\/)/.test(s);

/** The map with the debug ID of `script`, under both spellings that symbol tools read. */
export function withDebugId(map: RawSourceMap, script: string | Uint8Array): RawSourceMap {
  const id = debugIdOf(script);
  return { ...map, debugId: id, debug_id: id };
}
