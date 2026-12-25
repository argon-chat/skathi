// `sk symbolicate`: a host's crash report (crates/sk-crash/src/report.rs) with functions, files and lines in place of
// the native stack's offsets, from the symbol files of the release the host came from, and with the app's own source
// positions in the JavaScript stack, from the symbols folder of `sk publish`.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { mapperOf, type Mapper, type RawSourceMap } from "../sourcemap";
import { lookup, readModule, unpackSymbols, type Place, type SymbolModule } from "./breakpad";
import { ConfigError } from "./config";
import { fetchSymbols } from "./host-fetch";
import { SCRIPT_URL, type SymbolsManifest } from "./symbols";

/** What a native-image build names its input in stack frames. */
const AOT_INPUT = "./native-input.js";

export interface ReportFrame {
  index: number;
  /** Null for code the engine generated. */
  module: string | null;
  offset: number;
  uncertain: boolean;
}

export interface CrashReport {
  /** The lines before the native stack, as they are. */
  head: string[];
  /** The Skathi version of the host; null in a report that does not say. */
  skathi: string | null;
  /** The app's build, as `manifest.json` in its symbols folder has it. */
  build: string | null;
  panic: boolean;
  frames: ReportFrame[];
  modules: Map<string, string>;
  javascript: string[];
  /** Lines of other code before the app's script in its native image. */
  scriptStart: number;
}

/** The version becomes part of a URL and of a cache path. */
const HOST = /^Skathi (\d+\.\d+\.\d+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?)(?: |$)/;

export function parseReport(text: string): CrashReport {
  // The file comes from someone else and what is in it goes to a terminal.
  const lines = text
    .replace(/^\uFEFF/, "")
    .split(/\r?\n/)
    .map((l) => l.replace(/\p{Cc}/gu, ""));
  if (!/^Skathi crash report \d+$/.test(lines[0] ?? "")) {
    throw new ConfigError("this is not a Skathi crash report: its first line is not `Skathi crash report 1`");
  }
  if (lines[0] !== "Skathi crash report 1") {
    throw new ConfigError(`this sk does not read a ${lines[0]!.slice(7)}: update it (bun add -d @skathi-native/cli)`);
  }
  const at = lines.indexOf("Native stack:");
  const head = lines.slice(0, at < 0 ? lines.length : at);
  while (head.at(-1) === "") head.pop();
  const field = (name: string) => head.find((l) => l.startsWith(`${name}: `))?.slice(name.length + 2) ?? null;
  const section = (title: string) => {
    const from = lines.indexOf(`${title}:`);
    if (from < 0) return [];
    const to = lines.indexOf("", from);
    return lines.slice(from + 1, to < 0 ? lines.length : to).map((l) => l.replace(/^ {2}/, ""));
  };
  const report: CrashReport = {
    head,
    skathi: HOST.exec(field("Host") ?? "")?.[1] ?? null,
    build: field("Build"),
    panic: field("Panic") !== null,
    frames: [],
    modules: new Map(),
    javascript: section("JavaScript stack"),
    scriptStart: 0,
  };
  for (const line of section("Native stack")) {
    const match = /^(\d+) (?:\(generated code\)|(.+)\+0x([0-9a-f]+))( \?)?$/.exec(line);
    if (!match) continue;
    report.frames.push({
      index: Number(match[1]),
      module: match[2] ?? null,
      offset: parseInt(match[3] ?? "0", 16),
      uncertain: match[4] !== undefined,
    });
  }
  for (const line of section("Modules")) {
    const match = /^(.+) ([0-9A-F]{33,40})$/.exec(line);
    if (match) report.modules.set(match[1]!, match[2]!);
  }
  const start = /^\(the app's script starts after line (\d+)\)$/.exec(report.javascript[0] ?? "");
  if (start) {
    report.scriptStart = Number(start[1]);
    report.javascript.shift();
  }
  return report;
}

/** The frames of the panic itself, up to the function that panicked. */
const PANIC_ENTRY =
  /^(?:core::panicking::|std::panicking::|std::rt::(?:begin_)?panic|rust_begin_unwind|__rustc::|core::(?:option|result|cell|slice::index|str)::(?:\w+::)*\w*(?:fail|panic)\w*)/;

/** Where the stack of a panic begins to say something: after the last function that only carries it out. */
export function skipPanic(places: readonly (readonly Place[] | undefined)[]): number {
  let from = 0;
  for (let i = 0; i < Math.min(places.length, 24); i++) {
    if (places[i]?.some((p) => !p.near && PANIC_ENTRY.test(p.name))) from = i + 1;
  }
  return from < places.length ? from : 0;
}

export interface SymbolicateOptions {
  /** Symbol files or folders of them, and the symbols folder of `sk publish`. */
  symbols?: readonly string[];
  log?: (line: string) => void;
}

interface Sources {
  files: { module: SymbolModule; read: () => Uint8Array }[];
  app: { dir: string; manifest: SymbolsManifest } | null;
}

function collect(paths: readonly string[]): Sources {
  const sources: Sources = { files: [], app: null };
  for (const path of paths) {
    if (!existsSync(path)) throw new ConfigError(`--symbols ${path}: there is no such file or folder`);
    const folder = statSync(path).isDirectory();
    const files = folder ? readdirSync(path).map((n) => join(path, n)) : [path];
    for (const file of files.filter((f) => /\.sym(?:\.(?:gz|zst))?$/.test(f))) {
      const bytes = unpackSymbols(new Uint8Array(readFileSync(file)));
      const module = readModule(bytes);
      if (!module) throw new ConfigError(`${file} is not a Breakpad symbol file`);
      sources.files.push({ module, read: () => bytes });
    }
    const manifest = join(path, "manifest.json");
    if (folder && existsSync(manifest)) {
      const read = JSON.parse(readFileSync(manifest, "utf8")) as SymbolsManifest;
      if (read.schema === "skathi.symbols") sources.app = { dir: path, manifest: read };
    }
  }
  return sources;
}

export async function symbolicate(text: string, options: SymbolicateOptions = {}): Promise<string> {
  const report = parseReport(text);
  const sources = collect(options.symbols ?? []);
  const notes: string[] = [];
  const known = new Map<ReportFrame, Place[]>();

  const byModule = new Map<string, ReportFrame[]>();
  for (const frame of report.frames) {
    if (frame.module === null) continue;
    const list = byModule.get(frame.module) ?? [];
    list.push(frame);
    byModule.set(frame.module, list);
  }
  /** Frames of the app's image, whose places are positions in its input script. */
  const inImage = new Map<ReportFrame, ScriptPlace[]>();
  // A return address is after its call, which can be the last thing a function does.
  const address = (f: ReportFrame) => (f.index > 0 ? f.offset - 1 : f.offset);
  const apply = (frames: ReportFrame[], file: Uint8Array) => {
    const places = lookup(file, frames.map(address));
    for (const frame of frames) {
      const found = places.get(address(frame));
      if (found && !known.has(frame)) known.set(frame, found);
    }
  };

  const app = sources.app;
  const maps = app && sameBuildOf(app, report) ? scriptMaps(app.dir, app.manifest) : new Map<string, Mapper>();
  const map = maps.get(SCRIPT_URL) ?? null;
  const sameBuild = app !== null && sameBuildOf(app, report);
  if (app && !sameBuild) {
    notes.push(
      `${app.dir} belongs to another build of the app than the report: its symbols were not used. ` +
        "Pass the symbols folder that sk publish wrote with this build",
    );
  }
  const release = await releaseSymbols(report, sources, byModule, notes, options.log);
  for (const [module, frames] of byModule) {
    const id = report.modules.get(module);
    // An app's native image has no id of its own; the report's build stands for it.
    const image = app && sameBuild ? app.manifest.image : undefined;
    let hostFrames = frames;
    if (image?.module === module) {
      const offsets = frames.map((f) => f.offset - image.address);
      const places = lookupImage(readFileSync(join(app!.dir, image.path), "utf8"), offsets);
      frames.forEach((frame, i) => {
        const found = places.get(offsets[i]!);
        if (found) inImage.set(frame, found);
      });
      // A single-file app has the image after everything the host's own symbols describe.
      hostFrames = frames.filter((f) => f.offset < image.address);
    }
    const file = sources.files.find((f) => id !== undefined && f.module.id === id)?.read() ?? release.get(module);
    if (file) apply(hostFrames, file);
  }

  const out = [...report.head, "", "Native stack:"];
  const places = report.frames.map((f) => known.get(f));
  const from = report.panic ? skipPanic(places) : 0;
  const width = String(report.frames.at(-1)?.index ?? 0).length;
  report.frames.forEach((frame, i) => {
    if (i < from) return;
    const number = String(frame.index).padStart(width);
    const mark = frame.uncertain ? " ?" : "";
    const raw = frame.module === null ? "(generated code)" : `${frame.module}+0x${frame.offset.toString(16)}`;
    const script = inImage.get(frame);
    if (script) {
      const start = app?.manifest.image?.lineOffset ?? 0;
      script.forEach((place, depth) => {
        const inlined = depth < script.length - 1 ? " (inlined)" : "";
        out.push(`  ${number} ${place.name}${inlined}${scriptPlace(place, start, map)}${mark}`);
      });
      return;
    }
    const found = places[i];
    if (!found) out.push(`  ${number} ${raw}${mark}`);
    for (const place of found ?? []) {
      const where = place.file ? ` at ${place.file}${place.line ? `:${place.line}` : ""}` : "";
      const how = place.inlined ? " (inlined)" : place.near ? ` (or a function after it) ${raw}` : "";
      out.push(`  ${number} ${place.name}${how}${where}${mark}`);
    }
  });
  if (!report.frames.length) out.push("  (not available)");

  if (report.javascript.length) {
    out.push("", "JavaScript stack:");
    if (!map) {
      notes.push(
        "the JavaScript stack is as the app reported it: pass --symbols <release>/.sk/symbols, the folder " +
          "sk publish wrote with this build, for the lines of the app's own files",
      );
    }
    for (const line of report.javascript) out.push(`  ${javascriptFrame(line, report.scriptStart, maps)}`);
  }
  if (notes.length) out.push("", ...notes.map((n) => `note: ${n}`));
  return `${out.join("\n")}\n`;
}

const sameBuildOf = (app: NonNullable<Sources["app"]>, report: CrashReport) =>
  report.build === null || app.manifest.app.build === report.build;

interface ScriptPlace {
  name: string;
  line: number;
  column: number;
}

/** What `sk-aot symbols` says of each of `offsets` in the image: the call before a return address, else the function. */
export function lookupImage(text: string, offsets: readonly number[]): Map<number, ScriptPlace[]> {
  const calls = new Map<number, ScriptPlace[]>();
  const functions = new Map<number, ScriptPlace[]>();
  const wanted = new Set(offsets);
  for (const line of text.split("\n")) {
    const words = line.split("\t");
    const offset = Number(words[1]);
    if (words[0] === "C" && wanted.has(offset)) {
      const place = { line: Number(words[2]), column: Number(words[3]), name: words[4] ?? "?" };
      calls.set(offset, [...(calls.get(offset) ?? []), place]);
    } else if (words[0] === "F") {
      for (const at of wanted) {
        if (at < offset || at >= offset + Number(words[2])) continue;
        functions.set(at, [{ line: Number(words[3]), column: Number(words[4]), name: words[5] ?? "?" }]);
      }
    }
  }
  return new Map([...functions, ...calls]);
}

function scriptPlace(place: ScriptPlace, start: number, map: Mapper | null): string {
  if (place.line <= start) return "";
  const line = place.line - start;
  const origin = map?.(line - 1, place.column - 1);
  return origin
    ? ` at ${origin.source}:${origin.line + 1}:${origin.column + 1}`
    : ` at ${SCRIPT_URL}:${line}:${place.column}`;
}

/** The release's symbols for each module that needs them. */
async function releaseSymbols(
  report: CrashReport,
  sources: Sources,
  byModule: Map<string, ReportFrame[]>,
  notes: string[],
  log?: (line: string) => void,
): Promise<Map<string, Uint8Array>> {
  const found = new Map<string, Uint8Array>();
  const have = new Set(sources.files.map((f) => f.module.id));
  const ids = [...byModule.keys()].flatMap((module) => {
    const id = report.modules.get(module);
    return id === undefined || have.has(id) ? [] : [{ module, id }];
  });
  if (!report.frames.length || (have.size && [...report.modules.values()].some((id) => have.has(id)))) return found;
  if (report.skathi === null) {
    notes.push("the report does not name the Skathi version of its host: pass its symbols with --symbols <file>");
    return found;
  }
  const answer = await fetchSymbols(
    report.skathi,
    ids.map(({ id }) => id),
    log,
  );
  if (answer.kind === "none") {
    notes.push(`the release of Skathi ${report.skathi} has no symbols, so the native stack stays as offsets`);
  } else if (answer.kind === "unknown") {
    notes.push(
      `none of the modules on the stack is a host of the Skathi ${report.skathi} release. The host was built from a ` +
        "checkout or is an embedder's own executable: pass its symbols with --symbols <file.sym>, made by " +
        "dump_syms from the executable's PDB, dSYM or unstripped file",
    );
  } else {
    for (const { module, id } of ids) if (id === answer.debugId) found.set(module, answer.file);
  }
  return found;
}

/** Of the app's script and its workers, by URL. */
function scriptMaps(dir: string, manifest: SymbolsManifest): Map<string, Mapper> {
  const maps = new Map<string, Mapper>();
  for (const { url, sourceMap } of manifest.files) {
    if (!sourceMap || !existsSync(join(dir, sourceMap))) continue;
    const map = JSON.parse(readFileSync(join(dir, sourceMap), "utf8")) as RawSourceMap;
    maps.set(
      url,
      mapperOf(map, (source, index) => source?.replace(/^(?:\.\.\/)+/, "") ?? `source ${index}`),
    );
  }
  return maps;
}

/** One `name@url:line:column` of JavaScriptCore's stack. */
export function javascriptFrame(line: string, scriptStart: number, maps: ReadonlyMap<string, Mapper>): string {
  const match = /^(.*?)@(.+?):(\d+):(\d+)$/.exec(line);
  if (!match) return line;
  const [, name, url, row, column] = match;
  const inImage = url === AOT_INPUT && scriptStart > 0 && Number(row) > scriptStart;
  const script = inImage ? SCRIPT_URL : url!;
  if (script !== SCRIPT_URL && !maps.has(script)) return line;
  const real = Number(row) - (inImage ? scriptStart : 0);
  const origin = maps.get(script)?.(real - 1, Number(column) - 1);
  const at = origin ? `${origin.source}:${origin.line + 1}:${origin.column + 1}` : `${script}:${real}:${column}`;
  return `${name || "(anonymous)"} at ${at}`;
}
