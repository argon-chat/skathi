// `Path` of `skathi:fs`: string work only, so it stays in JS, where a call into the host would cost
// more than the work. Both rule sets live here so the Windows one is tested on every platform.

export interface PathApi {
  /** `"\\"` on Windows, `"/"` elsewhere. */
  readonly sep: "/" | "\\";
  /** The parts joined with `sep`, then normalized. No parts, or only empty ones, is `"."`. */
  join(...parts: string[]): string;
  /** `.` and `..` resolved without the disk, separators made `sep`, no separator at the end. */
  normalize(path: string): string;
  /** The folder part: `"/a/b"` for `"/a/b/c.txt"`, the root for a root, `"."` for a bare name. */
  dirname(path: string): string;
  /** The last part, without `suffix` when it ends with it. */
  basename(path: string, suffix?: string): string;
  /** From the last `.` of the last part, `".txt"`; `""` without one or for a name starting with it. */
  extname(path: string): string;
  /** Whether `skathi:fs` takes it: from `/`, or on Windows from a drive (`C:\`) or a share (`\\server\share`). */
  isAbsolute(path: string): boolean;
  /** The path from `from` to `to`; `to` itself when they are on different drives or shares. */
  relative(from: string, to: string): string;
}

interface Parsed {
  root: string;
  parts: string[];
}

export function pathRules(windows: boolean): PathApi {
  const sep = windows ? "\\" : "/";
  const isSep = windows ? (c: string) => c === "/" || c === "\\" : (c: string) => c === "/";
  const same = windows
    ? (a: string, b: string) => a.toLowerCase() === b.toLowerCase()
    : (a: string, b: string) => a === b;

  function rootOf(path: string): string {
    if (!windows) return path.startsWith("/") ? "/" : "";
    const p = path.replaceAll("/", "\\");
    const unc = /^\\\\([^\\]+)\\([^\\]+)(\\|$)/.exec(p);
    if (unc) return `\\\\${unc[1]}\\${unc[2]}\\`;
    const drive = /^([A-Za-z]:)(\\?)/.exec(p);
    if (drive) return drive[1]!.toUpperCase() + drive[2];
    return p.startsWith("\\") ? "\\" : "";
  }

  function split(path: string): Parsed {
    const root = rootOf(path);
    const rest = path.slice(root.length);
    const parts: string[] = [];
    let part = "";
    for (const c of rest) {
      if (isSep(c)) {
        if (part) parts.push(part);
        part = "";
      } else part += c;
    }
    if (part) parts.push(part);
    return { root, parts };
  }

  function resolved({ root, parts }: Parsed): Parsed {
    const out: string[] = [];
    for (const part of parts) {
      if (part === ".") continue;
      if (part === "..") {
        if (out.length && out[out.length - 1] !== "..") out.pop();
        else if (!root) out.push("..");
        continue;
      }
      out.push(part);
    }
    return { root, parts: out };
  }

  const text = ({ root, parts }: Parsed) => root + parts.join(sep) || ".";

  const normalize = (path: string) => (path === "" ? "." : text(resolved(split(path))));

  return {
    sep,
    join: (...parts) => normalize(parts.filter((p) => p !== "").join(sep)),
    normalize,
    dirname(path) {
      const { root, parts } = split(path);
      if (!parts.length) return root || ".";
      return root + parts.slice(0, -1).join(sep) || ".";
    },
    basename(path, suffix) {
      const last = split(path).parts.at(-1) ?? "";
      return suffix && last !== suffix && last.endsWith(suffix) ? last.slice(0, -suffix.length) : last;
    },
    extname(path) {
      const last = split(path).parts.at(-1) ?? "";
      const dot = last.lastIndexOf(".");
      return dot > 0 ? last.slice(dot) : "";
    },
    isAbsolute(path) {
      if (!windows) return rootOf(path) === "/";
      return rootOf(path).length > 2 && !/^[\\/]{2}[?.][\\/]/.test(path);
    },
    relative(from, to) {
      const a = resolved(split(from));
      const b = resolved(split(to));
      if (!same(a.root, b.root)) return text(b);
      let common = 0;
      while (common < a.parts.length && common < b.parts.length && same(a.parts[common]!, b.parts[common]!)) common++;
      return [...a.parts.slice(common).map(() => ".."), ...b.parts.slice(common)].join(sep);
    },
  };
}
