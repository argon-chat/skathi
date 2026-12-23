// Breakpad symbol files, the one format `sk symbolicate` reads: scripts/release-hosts.ts makes them with dump_syms from a
// PDB, DWARF in ELF or DWARF in Mach-O. Addresses are offsets from the module's base.

export interface SymbolModule {
  os: string;
  arch: string;
  /** The module's GUID, UUID or build id, then its age, as a crash report has it. */
  id: string;
  name: string;
}

export interface Place {
  name: string;
  file?: string;
  line?: number;
  /** `name` was inlined into the place after it. */
  inlined?: true;
  /** Only an exported name before the address is known. */
  near?: true;
}

const LF = 10;
const SPACE = 32;
const decoder = new TextDecoder();

export function readModule(file: Uint8Array): SymbolModule | null {
  const end = file.indexOf(LF);
  const line = decoder.decode(file.subarray(0, Math.min(end < 0 ? file.length : end, 1024))).trimEnd();
  const match = /^MODULE (\S+) (\S+) (\S+) (.+)$/.exec(line);
  return match && { os: match[1]!, arch: match[2]!, id: match[3]!, name: match[4]! };
}

interface Function {
  /** The bytes of its FUNC line, and of the lines after it. */
  start: number;
  end: number;
  address: number;
}

const hex = (file: Uint8Array, from: number): { value: number; next: number } => {
  let value = 0;
  let at = from;
  for (; at < file.length; at++) {
    const c = file[at]!;
    const digit = c >= 48 && c <= 57 ? c - 48 : c >= 97 && c <= 102 ? c - 87 : c >= 65 && c <= 70 ? c - 55 : -1;
    if (digit < 0) break;
    value = value * 16 + digit;
  }
  return { value, next: at };
};

/** The places of each of `offsets`, innermost first; nothing for an offset no symbol covers. */
export function lookup(file: Uint8Array, offsets: readonly number[]): Map<number, Place[]> {
  const wanted = [...new Set(offsets)].sort((a, b) => a - b);
  const functions = new Map<number, Function>();
  const publics = new Map<number, { address: number; line: number }>();
  const files = new Map<string, number>();
  const origins = new Map<string, number>();
  const atOrAfter = (address: number) => {
    let lo = 0;
    let hi = wanted.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (wanted[mid]! < address) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  };
  const text = (from: number) => {
    const end = file.indexOf(LF, from);
    return decoder.decode(file.subarray(from, end < 0 ? file.length : end)).trimEnd();
  };
  /** The address after a FUNC or PUBLIC keyword, past the `m` of a folded symbol. */
  const address = (at: number) => hex(file, file[at] === 109 && file[at + 1] === SPACE ? at + 2 : at);

  let open: Function | null = null;
  for (let at = 0; at < file.length;) {
    const first = file[at]!;
    const second = file[at + 1]!;
    if (first === 70 && second === 85) {
      // FUNC
      if (open) open.end = at;
      open = null;
      const start = address(at + 5);
      const size = hex(file, start.next + 1).value;
      for (let i = atOrAfter(start.value); i < wanted.length && wanted[i]! < start.value + size; i++) {
        open ??= { start: at, end: file.length, address: start.value };
        const known = functions.get(wanted[i]!);
        if (!known || known.address < start.value) functions.set(wanted[i]!, open);
      }
    } else if (first === 80 && second === 85) {
      // PUBLIC
      if (open) open.end = at;
      open = null;
      const start = address(at + 7).value;
      for (let i = atOrAfter(start); i < wanted.length; i++) {
        const known = publics.get(wanted[i]!);
        if (!known || known.address <= start) publics.set(wanted[i]!, { address: start, line: at });
      }
    } else if (first === 70 && second === 73) {
      // FILE
      const end = file.indexOf(SPACE, at + 5);
      files.set(decoder.decode(file.subarray(at + 5, end)), end + 1);
    } else if (first === 73 && file[at + 6] === 95) {
      // INLINE_ORIGIN
      const end = file.indexOf(SPACE, at + 14);
      origins.set(decoder.decode(file.subarray(at + 14, end)), end + 1);
    } else if (first === 83 && second === 84) {
      // STACK
      if (open) open.end = at;
      open = null;
    }
    const next = file.indexOf(LF, at);
    if (next < 0) break;
    at = next + 1;
  }

  const fileName = (id: string) => {
    const at = files.get(id);
    return at === undefined ? undefined : text(at);
  };
  const places = new Map<number, Place[]>();
  for (const offset of wanted) {
    const found = functions.get(offset);
    if (found) {
      places.set(
        offset,
        inFunction(offset, decoder.decode(file.subarray(found.start, found.end)), fileName, (id) => {
          const at = origins.get(id);
          return at === undefined ? "?" : text(at);
        }),
      );
      continue;
    }
    const near = publics.get(offset);
    if (near) {
      const name = /^PUBLIC (?:m )?\S+ \S+ (.*)$/.exec(text(near.line))?.[1] ?? "?";
      places.set(offset, [{ name, near: true }]);
    }
  }
  return places;
}

function inFunction(
  offset: number,
  record: string,
  fileName: (id: string) => string | undefined,
  originName: (id: string) => string,
): Place[] {
  const lines = record.split("\n");
  const name = /^FUNC (?:m )?\S+ \S+ \S+ (.*?)\r?$/.exec(lines[0]!)?.[1] ?? "?";
  const inlines: { nest: number; name: string; line: number; file: string | undefined }[] = [];
  let at: { line: number; file: string | undefined } | null = null;
  const covers = (address: string, size: string) => {
    const start = parseInt(address, 16);
    return offset >= start && offset < start + parseInt(size, 16);
  };
  for (const line of lines.slice(1)) {
    const words = line.trimEnd().split(" ");
    if (words[0] === "INLINE") {
      const [, nest, callLine, callFile, origin, ...ranges] = words;
      for (let i = 0; i + 1 < ranges.length; i += 2) {
        if (!covers(ranges[i]!, ranges[i + 1]!)) continue;
        inlines.push({
          nest: Number(nest),
          name: originName(origin!),
          line: Number(callLine),
          file: fileName(callFile!),
        });
        break;
      }
    } else if (words.length === 4 && !at && covers(words[0]!, words[1]!)) {
      at = { line: Number(words[2]), file: fileName(words[3]!) };
    }
  }
  const place = (name: string, where: { line: number; file: string | undefined } | null, inlined: boolean): Place => ({
    name,
    ...(where?.file !== undefined && { file: where.file }),
    ...(where && where.line > 0 && { line: where.line }),
    ...(inlined && { inlined: true as const }),
  });
  inlines.sort((a, b) => b.nest - a.nest);
  const places: Place[] = [];
  let where = at;
  for (const inline of inlines) {
    places.push(place(inline.name, where, true));
    where = { line: inline.line, file: inline.file };
  }
  places.push(place(name, where, false));
  return places;
}

/**
 * What of dump_syms's output a release keeps: no unwind records, which the report's stack does not need, and source
 * paths without the folders of the machine that built it.
 */
export function trimSymbols(file: Uint8Array, checkout: string): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(file.length);
  const encoder = new TextEncoder();
  let length = 0;
  let from = 0;
  const keep = (end: number) => {
    out.set(file.subarray(from, end), length);
    length += end - from;
  };
  for (let at = 0; at < file.length;) {
    const next = file.indexOf(LF, at);
    const end = next < 0 ? file.length : next + 1;
    if (file[at] === 83 && file[at + 1] === 84) {
      keep(at);
      from = end;
    } else if (file[at] === 70 && file[at + 1] === 73) {
      const [, id, path] = /^FILE (\S+) (.*?)\r?\n?$/.exec(decoder.decode(file.subarray(at, end)))!;
      keep(at);
      from = end;
      const line = encoder.encode(`FILE ${id} ${sourceName(path!, checkout)}\n`);
      // The name is never longer than the path it replaces.
      out.set(line, length);
      length += line.length;
    }
    at = end;
  }
  keep(file.length);
  return out.slice(0, length);
}

/** `crates/sk-app/src/js.rs` for a file of the checkout, `image-0.25.1/src/lib.rs` for a crate's. */
export function sourceName(path: string, checkout: string): string {
  const slashed = path.replaceAll("\\", "/").replace(/^\/\/\?\//, "");
  const root = `${checkout.replaceAll("\\", "/").replace(/\/+$/, "")}/`;
  if (slashed.toLowerCase().startsWith(root.toLowerCase())) return slashed.slice(root.length);
  const crate = /\/(?:registry\/src|git\/checkouts)\/[^/]+\/(.+)$/.exec(slashed);
  if (crate) return crate[1]!;
  const std = /\/rustlib\/src\/rust\/(.+)$/.exec(slashed) ?? /^\/rustc\/[^/]+\/(.+)$/.exec(slashed);
  if (std) return std[1]!;
  if (!/^(?:[a-zA-Z]:)?\//.test(slashed)) return slashed;
  return slashed.split("/").slice(-3).join("/");
}
