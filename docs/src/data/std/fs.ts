import { importLine, section } from "./shared";

const REACH =
  'The app\'s own folders, [`dirs.data`, `dirs.config`, `dirs.cache`, `dirs.logs` and `dirs.temp`](/std/fs-dirs/), need no permission; the first write makes them. Any other path must be under an entry of [`"permissions.fs"`](/sk-config/#permissions) in sk.config.json: `"read"` for reading, `"write"` for both. An entry is an absolute path or starts with `$HOME`, `$DOCUMENTS`, `$DOWNLOADS` or `$DESKTOP`; an object `{ "windows": …, "macos": …, "linux": … }` gives one per platform. The folders the host writes itself (storage, the HTTP and bytecode caches, the WebView profile) are refused even when an entry covers them. An app embedded in another program reaches what that program allows with `Builder::allow_fs_read()` and `Builder::allow_fs_write()`, and the `fs` feature of the `skathi` crate must be on.';
const RESOLVED =
  "A path is checked as the file it reaches: links are followed, `..` is applied after them, so a link inside an allowed folder that points out of it is refused. On Windows and macOS the part that does not exist yet is compared without regard to case. On Windows a short name is compared as the long one; device names (`CON`, `NUL`), `file:stream`, trailing dots and the `\\\\?\\` and `\\\\.\\` forms are refused; and a network share is reached only through an entry on that share, so no server is contacted for a path the app may not use. The file is opened without following a last link and its real path is checked again, so a link swapped in between does not lead out.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened: `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"ENOTDIR"`, `"EISDIR"`, `"ENOTEMPTY"`, `"EXDEV"`, `"ENOSPC"`, `"EBUSY"`, `"ENOTSUP"` and the rest, the same names on every platform. `osError` is the system\'s own number and `path` the path. A path outside the folders above is `"EFORBIDDEN"`, a `NotAllowedError` whose message names the entry to add.';
const WORKERS =
  "Every call runs on one of four worker threads and settles on the next frame; the JS thread never waits on the disk. Only the path check that needs no disk runs before the call returns.";

export const fs = section("skathi:fs", [
  {
    slug: "fs",
    name: "fs",
    kind: "object",
    summary:
      "Files and folders by path: read, write, list, copy, move and remove, inside the app's folders and the ones sk.config.json allows.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.readBytes(path: string): Promise<Uint8Array>
fs.readText(path: string, options?: { encoding?: string; fatal?: boolean }): Promise<string>
fs.write(path: string, data: Data, options?: WriteOptions): Promise<void>
fs.append(path: string, data: Data, options?: { encoding?: string; sync?: boolean }): Promise<void>
fs.list(path: string): Promise<DirEntry[]>
fs.createDir(path: string, options?: { recursive?: boolean }): Promise<void>
fs.createTemp(options?: { directory?: boolean; prefix?: string; suffix?: string }): Promise<string>
fs.stat(path: string, options?: { followLinks?: boolean }): Promise<FileInfo>
fs.exists(path: string): Promise<boolean>
fs.readLink(path: string): Promise<string>
fs.realPath(path: string): Promise<string>
fs.space(path: string): Promise<DiskSpace>
fs.rename(from: string, to: string, options?: { overwrite?: boolean }): Promise<void>
fs.copy(from: string, to: string, options?: { overwrite?: boolean; recursive?: boolean }): Promise<void>
fs.remove(path: string, options?: { recursive?: boolean; missingOk?: boolean }): Promise<void>`,
    notes: [
      REACH,
      RESOLVED,
      "Every path is absolute. Build one from [`dirs`](/std/fs-dirs/) with [`Path.join()`](/std/fs-path/); a relative path is a `TypeError`.",
      '`list` gives one level, `{ name, path, kind }`, with a link as `"symlink"` whatever it points at. `stat` follows links unless `followLinks` is `false`. `exists` answers `false` only when the path is not there: a path outside the permissions still rejects.',
      "`rename` and `copy` refuse to replace what is there unless `overwrite` is `true`. `rename` moves a link, not what it points at, and rejects with `EXDEV` across volumes. `copy` of a folder needs `recursive` and stops with `ENOTSUP` at a link inside the source or, with `overwrite`, inside the target. `remove` of a folder needs `recursive`, which never follows a link. A folder that holds one of the host's folders cannot be renamed, removed or copied whole.",
      "`createTemp` makes a file, or a folder with `directory`, under `dirs.temp` with a name no one else has, and answers its path. The host does not clear `dirs.temp`: remove what you make.",
      ERRORS,
      WORKERS,
      '`sk check` compares a literal absolute path with the literal entries of `"permissions.fs"` (SK6008), warns about an entry that opens a whole home folder or disk (SK6009), and warns about a package in node_modules that imports `skathi:fs` (SK6005).',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: the path is outside the app\'s folders and `"permissions.fs"`, a link leads out of them, it is one of the host\'s folders, or a write was asked of a `"read"` entry.',
      "`NotSupportedError`: the host was built without the `fs` feature. Hosts that `sk build` uses have it.",
      "`TypeError`: a path that is not a string, is relative, or has a NUL character or a lone surrogate; on Windows also a device path or a name Windows does not take as a file name.",
      "`RangeError`: a file over 1 GiB given to `readBytes` or `readText`, or an encoding `skathi:encoding` does not know.",
    ],
    examples: [
      {
        title: "Keep a list of recent files",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

const file = Path.join(dirs.data, "recent.json");
const recent: string[] = (await fs.exists(file)) ? JSON.parse(await fs.readText(file)) : [];
recent.unshift(opened);
await fs.write(file, JSON.stringify(recent.slice(0, 20)), { atomic: true });`,
      },
      {
        title: "Read a folder the user keeps reports in",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "fs": { "read": ["$DOCUMENTS/Reports"] } }',
        code: `import { dirs, fs, Path } from "skathi:fs";

const folder = Path.join(dirs.documents, "Reports");
const csv = (await fs.list(folder)).filter((e) => e.kind === "file" && Path.extname(e.name) === ".csv");`,
      },
    ],
    related: ["fs-write", "fs-dirs", "fs-path"],
    aliases: [
      "file system",
      "filesystem",
      "files",
      "readFile",
      "writeFile",
      "readdir",
      "mkdir",
      "unlink",
      "rmdir",
      "stat",
      "exists",
      "readText",
      "readBytes",
      "list",
      "rename",
      "copy",
      "remove",
      "EFORBIDDEN",
      "FileSystemError",
    ],
  },
  {
    slug: "fs-write",
    name: "fs.write()",
    kind: "function",
    summary: "Makes a file or replaces what is in it, optionally all at once so no reader sees half of it.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.write(path: string, data: Data, options?: WriteOptions): Promise<void>

type Data = string | BufferSource | NativeBuffer | Blob

interface WriteOptions {
  atomic?: boolean     // default false
  exclusive?: boolean  // EEXIST when the file is there
  sync?: boolean       // on the disk before the promise settles
  encoding?: string    // for a string; default "utf-8"
}`,
    params: [
      {
        name: "path",
        type: "string",
        description: "Absolute. The folder must be there, except the app's own folders.",
      },
      {
        name: "data",
        type: "Data",
        description:
          "A string is encoded with `encoding`. A [`NativeBuffer`](/std/native-buffer/) is lent to the worker without a copy and is detached until the call settles; an `ArrayBuffer` or typed array is copied once.",
      },
      { name: "options", type: "WriteOptions", description: "See below." },
    ],
    returns: "A promise that settles once the file is written.",
    notes: [
      "`atomic` writes a file beside the target, syncs it, and swaps it in: a reader, or the app after a crash, sees the old content or the new one, never a mix. Use it for settings and documents. On macOS and Linux the new file keeps the old one's mode, and a link stays a link with its target replaced.",
      "Without `atomic` the file is cut to nothing and written in place: cheaper, but a crash in between leaves it short.",
      "`exclusive` rejects with `EEXIST` when the file is already there, also when another process makes it at the same moment.",
      "`fs.append()` adds to the end and makes the file when it is not there.",
      REACH,
    ],
    edgeCases: [
      "`EISDIR`: the path is a folder. `ENOENT`: its folder is not there.",
      "`ENOSPC`: the disk is full; with `atomic` the old file is left as it was.",
    ],
    examples: [
      {
        title: "Save settings safely",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

await fs.write(Path.join(dirs.config, "settings.json"), JSON.stringify(settings, null, 2), { atomic: true });`,
      },
    ],
    related: ["fs", "fs-dirs"],
    aliases: ["writeFile", "atomic write", "save", "append", "appendFile", "WriteOptions"],
  },
  {
    slug: "fs-dirs",
    name: "dirs",
    kind: "object",
    summary: "The app's own folders, which need no permission, and the user's home, documents, downloads and desktop.",
    syntax: `${importLine("skathi:fs", "dirs")}

readonly dirs.data: string
readonly dirs.config: string
readonly dirs.cache: string
readonly dirs.logs: string
readonly dirs.temp: string
readonly dirs.home: string
readonly dirs.documents: string
readonly dirs.downloads: string
readonly dirs.desktop: string`,
    notes: [
      "`data`, `config`, `cache`, `logs` and `temp` belong to the app and are named after it: on Windows under `%LOCALAPPDATA%` and `%APPDATA%`, on macOS under `~/Library`, on Linux where the XDG variables say. They are made on the first write, `0700` on macOS and Linux. `cache` holds what can be lost.",
      "With `SK_DATA_DIR`, or `Builder::data_dir()` in an embedded app, all five are folders under that one.",
      'The user\'s folders are where the system says they are, `""` when it has none. Reaching them needs an entry in `"permissions.fs"`: `$HOME`, `$DOCUMENTS`, `$DOWNLOADS` and `$DESKTOP` stand for them there.',
      "The paths are read once and do not change while the app runs. `dirs` is there even in a host without the `fs` feature.",
    ],
    related: ["fs", "fs-path"],
    aliases: [
      "app data",
      "appData",
      "userData",
      "config folder",
      "cache folder",
      "temp folder",
      "home",
      "documents",
      "downloads",
      "desktop",
    ],
  },
  {
    slug: "fs-path",
    name: "Path",
    kind: "object",
    summary: "Path strings by the rules of the platform the app runs on, without the disk.",
    syntax: `${importLine("skathi:fs", "Path")}

readonly Path.sep: "\\\\" | "/"
Path.join(...parts: string[]): string
Path.normalize(path: string): string
Path.dirname(path: string): string
Path.basename(path: string, suffix?: string): string
Path.extname(path: string): string
Path.isAbsolute(path: string): boolean
Path.relative(from: string, to: string): string`,
    notes: [
      "On Windows both `/` and `\\` separate and the result uses `\\`; a path is absolute from a drive (`C:\\`) or a share (`\\\\server\\share`). Elsewhere only `/`.",
      "`normalize` and `join` resolve `.` and `..` as text; [`fs.realPath()`](/std/fs/) resolves links on the disk.",
      "`relative` answers `to` itself when the two are on different drives or shares.",
    ],
    examples: [
      {
        title: "A file beside another",
        lang: "ts",
        code: `import { Path } from "skathi:fs";

const backup = Path.join(Path.dirname(file), \`\${Path.basename(file, ".json")}.bak.json\`);`,
      },
    ],
    related: ["fs", "fs-dirs"],
    aliases: ["path", "join", "dirname", "basename", "extname", "normalize", "relative", "isAbsolute", "separator"],
  },
]);
