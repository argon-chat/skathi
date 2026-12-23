// Makes a Windows release host one that `sk build` can cut parts out of (packages/cli/cli/trim/cut.ts), and the table
// that says where they are. Nothing here lists functions: the link itself shows what only the guards of a part reach
// (graph.ts). The link is repeated with that code side by side, so that whole pages leave, and the table is read from
// the second link. A guard that is forgotten costs size: what anything else reaches stays.

import { spawnSync } from "node:child_process";
import {
  closeSync,
  copyFileSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { hostInfo, type HostInfo } from "../../packages/cli/cli/host";
import { sha256 } from "../../packages/cli/cli/host-fetch";
import { cutHost, TRIM_FORMAT, type TrimPart, type TrimTable } from "../../packages/cli/cli/trim/cut";
import { imagePe } from "../../packages/cli/cli/trim/pe";
import { groupsOf, readGraph, type Graph, type Group } from "./graph";

/**
 * The bytes a cut of each part alone must take off at least. Less means that something new refers to the part around
 * its guards; the names that do are in the link map.
 */
const MINIMUM: Readonly<Record<string, number>> = { webgpu: 4_000_000, webaudio: 3_500_000, lottie: 2_000_000 };

/** Input sections of these names are sorted by what follows the `$`; the linker leaves capitals to us. */
const GROUPED: Readonly<Record<string, string>> = { ".text": ".text$", ".rdata": ".rdata$", ".xdata": ".xdata$" };

export interface LinkFiles {
  exe: string;
  /** What the linker wrote for `SK_HOST_LINK_MAP`; the /LLDMAP is beside it. */
  map: string;
  /** The archive of `SK_HOST_LINK_REPRODUCE`. */
  reproduce: string;
}

function run(command: string, args: string[], cwd?: string): void {
  const r = spawnSync(command, args, { encoding: "utf8", maxBuffer: 1 << 28, ...(cwd ? { cwd } : {}) });
  if (r.error) throw new Error(`${command} did not start: ${r.error.message}`);
  if (r.status !== 0) throw new Error(`${command} failed (exit ${r.status}):\n${(r.stderr || r.stdout).slice(-4000)}`);
}

/** Renames the input sections of each group in the unpacked inputs, for the linker to put them side by side. */
function markGroups(g: Graph, groups: Group[]): void {
  if (groups.length > 26) throw new Error(`${groups.length} groups are more than the section names have letters for`);
  const edits = new Map<string, { at: number; name: Uint8Array }[]>();
  groups.forEach((group, n) => {
    for (const i of group.chunks) {
      const [origin] = g.origins[i]!;
      const start = GROUPED[g.chunks[i]!.section.split("$")[0]!];
      if (!origin || !start) continue;
      const name = new Uint8Array(8);
      name.set(new TextEncoder().encode(start + String.fromCharCode(65 + n)));
      const edit = { at: origin.input.at + origin.section.header, name };
      const file = edits.get(origin.input.file);
      if (file) file.push(edit);
      else edits.set(origin.input.file, [edit]);
    }
  });
  for (const [file, list] of edits) {
    const fd = openSync(file, "r+");
    try {
      for (const { at, name } of list) writeSync(fd, name, 0, 8, at);
    } finally {
      closeSync(fd);
    }
  }
}

function rustLld(): string {
  const r = spawnSync("rustc", ["--print", "sysroot"], { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`rustc --print sysroot failed: ${r.error?.message ?? r.stderr}`);
  return join(r.stdout.trim(), "lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe");
}

const pdbOf = (exe: string): string =>
  exe.replace(/([^\\/]+)\.exe$/, (_, name: string) => `${name.replaceAll("-", "_")}.pdb`);

/** Links the unpacked inputs again, over the outputs of the first link. */
function relink(inputs: string, files: LinkFiles): void {
  const script = readFileSync(join(inputs, "response.txt"), "utf8").split(/\r?\n/);
  const own = [`/OUT:${files.exe}`, `/PDB:${pdbOf(files.exe)}`, `/MAP:${files.map}`, `/LLDMAP:${files.map}.lld`];
  const kept = script.filter((line) => !/^"?\/(OUT|PDB|MAP|LLDMAP|REPRODUCE|IMPLIB)[:"]/i.test(line));
  // Tails shared between the strings of two parts would tie their data together.
  const lines = [...kept, `/IMPLIB:${join(inputs, "unused.lib")}`, "/OPT:NOLLDTAILMERGE", ...own.map((o) => `"${o}"`)];
  const response = join(inputs, "relink.txt");
  writeFileSync(response, lines.join("\n"));
  run(rustLld(), ["-flavor", "link", `@${response}`], inputs);
}

function tableOf(g: Graph, groups: Group[], parts: TrimPart[], exe: Uint8Array): TrimTable {
  const name = new Map(parts.map((p) => [p.id, p.name]));
  const state = g.chunks.find((c) => c.symbols.some((s) => s.includes("Bun__removableFeatureState")));
  const at = state && g.pe.offset(state.rva);
  if (!state || typeof at !== "number" || Buffer.from(exe.subarray(at, at + 7)).toString("latin1") !== "BUNFEAT")
    throw new Error("the link has no table of removed features (Bun__removableFeatureState)");
  return {
    format: TRIM_FORMAT,
    sha256: sha256(exe),
    parts,
    removal: state.rva + 24,
    groups: groups.map((group) => {
      const ranges: number[] = [];
      let last = -2;
      for (const i of group.chunks) {
        const { rva, size } = g.chunks[i]!;
        // The padding between neighbours goes with them; more than that is something the map does not list.
        const end = ranges.at(-2)! + ranges.at(-1)!;
        if (i === last + 1 && rva - end < 64) ranges[ranges.length - 1] = rva + size - ranges[ranges.length - 2]!;
        else ranges.push(rva, size);
        last = i;
      }
      return { when: group.when.map((set) => set.map((id) => name.get(id)!)), ranges };
    }),
  };
}

/** Every unwind record a cut left must read as it did, with its handler and the first of the handler's data. */
export function checkUnwind(whole: Uint8Array, cut: Uint8Array): void {
  const [a, b] = [imagePe(whole), imagePe(cut)];
  const same = (rva: number, size: number) => {
    const [x, y] = [a.offset(rva), b.offset(rva)];
    return x !== null && y !== null && Buffer.compare(whole.subarray(x, x + size), cut.subarray(y, y + size)) === 0;
  };
  const records = b.unwindRecords();
  for (const { start, end, info } of records) {
    let ok = same(start, end - start);
    for (let at: number | null = info; ok && at !== null;) {
      const head: number = a.offset(at)!;
      const flags: number = whole[head]! >> 3;
      const codes = 4 + 2 * ((whole[head + 2]! + 1) & ~1);
      ok = same(at, codes + (flags & 4 ? 12 : flags & 3 ? 8 : 0));
      if (ok && !(flags & 4) && flags & 3) ok = same(a.u32(head + codes), 1);
      at = flags & 4 ? a.u32(head + codes + 8) : null;
    }
    if (!ok) throw new Error(`the cut host's unwind record of the function at 0x${start.toString(16)} is damaged`);
  }
  if (!records.length) throw new Error("the cut host has no unwind records");
}

/** Cuts each part alone, then all of them, and asks each cut host what it is. */
function checkCuts(exe: Uint8Array, table: TrimTable, dir: string): string[] {
  const lines: string[] = [];
  const file = join(dir, "cut-host.exe");
  for (const removed of [...table.parts.map((p) => [p]), table.parts]) {
    const names = removed.map((p) => p.name).join(", ");
    const cut = cutHost(exe, table, removed);
    const saved = exe.length - cut.length;
    checkUnwind(exe, cut);
    writeFileSync(file, cut);
    const info: HostInfo = hostInfo(file);
    const gone = (info.trim ?? []).filter((p) => p.removed).map((p) => p.name);
    if (gone.join(", ") !== names) throw new Error(`the host cut without ${names} says it lacks ${gone.join(", ")}`);
    const minimum = removed.length === 1 ? (MINIMUM[names] ?? 0) : 0;
    if (saved < minimum) {
      throw new Error(
        `cutting ${names} takes ${saved} bytes off the host, less than ${minimum}: something reaches it around its ` +
          `guards (redjs::trim::with). Guard the new use, or lower MINIMUM in scripts/trim/table.ts if it shrank`,
      );
    }
    rmSync(file);
    lines.push(`without ${names}: ${(saved / 1e6).toFixed(2)} MB less`);
  }
  return lines;
}

/**
 * Links the host of `files` once more, ready to be cut, and returns its table. `dir` is for scratch files. When that
 * fails, `failed` hears why, and the host stays as it was linked: without a table, `sk publish` keeps every part.
 */
export function makeTrimmable(
  files: LinkFiles,
  dir: string,
  log: (line: string) => void,
  failed: (why: string) => void,
): TrimTable | null {
  const outputs = [files.exe, pdbOf(files.exe), files.map].map((file, i) => ({ file, copy: join(dir, `linked-${i}`) }));
  for (const { file, copy } of outputs) copyFileSync(file, copy);
  try {
    return groupParts(files, dir, log);
  } catch (error) {
    for (const { file, copy } of outputs) copyFileSync(copy, file);
    failed(error instanceof Error ? error.message : String(error));
    return null;
  } finally {
    const scratch = [
      ...outputs.map(({ copy }) => copy),
      files.reproduce,
      join(dir, "inputs"),
      join(dir, "cut-host.exe"),
    ];
    for (const path of scratch) rmSync(path, { recursive: true, force: true });
  }
}

function groupParts(files: LinkFiles, dir: string, log: (line: string) => void): TrimTable {
  const parts = (hostInfo(files.exe).trim ?? []).map(({ id, name, shown, names }) => ({ id, name, shown, names }));
  if (!parts.length) throw new Error(`${files.exe} names no parts that can be cut`);
  const unpacked = join(dir, "inputs");
  rmSync(unpacked, { recursive: true, force: true });
  mkdirSync(unpacked, { recursive: true });
  // Windows' own tar: another on PATH may take `C:` for a host name.
  run(join(process.env.SystemRoot ?? "C:/Windows", "System32/tar.exe"), ["-xf", files.reproduce, "-C", unpacked]);
  rmSync(files.reproduce);
  const [top, ...more] = readdirSync(unpacked);
  if (!top || more.length) throw new Error(`${files.reproduce} is not an archive of lld-link /reproduce`);
  const inputs = join(unpacked, top);
  const before = statSync(files.exe).size;
  const ids = parts.map((p) => p.id);
  const read = () => {
    const exe = new Uint8Array(readFileSync(files.exe));
    const graph = readGraph(exe, `${files.map}.lld`, inputs);
    for (const part of parts) {
      if (!graph.guards.includes(part.id)) throw new Error(`the host has no guard of ${part.name}`);
    }
    return { exe, graph, groups: groupsOf(graph, ids) };
  };
  const first = read();
  markGroups(first.graph, first.groups);
  relink(inputs, files);
  const { exe, graph, groups } = read();
  const table = tableOf(graph, groups, parts, exe);
  log(`grouped for trimming: ${((exe.length - before) / 1e6).toFixed(2)} MB more`);
  for (const line of checkCuts(exe, table, dir)) log(line);
  return table;
}
