import { importLine, section, type Module } from "./shared";

const REACH =
  'The app\'s own folders, [`dirs.data`, `dirs.config`, `dirs.cache`, `dirs.logs` and `dirs.temp`](/std/fs-dirs/), need no permission; the first write makes them. For paths outside those folders, use `fs.pathOf()` or add an entry to [`"permissions.fs"`](/sk-config/#permissions) in sk.config.json: `"read"` for reading, `"write"` for both. An entry is an absolute path or starts with `$HOME`, `$DOCUMENTS`, `$DOWNLOADS` or `$DESKTOP`; an object `{ "windows": …, "macos": …, "linux": … }` gives one per platform. The folders the host writes itself (storage, the HTTP and bytecode caches, the WebView profile) are refused even when an entry covers them. An app embedded in another program reaches what that program allows with `Builder::allow_fs_read()` and `Builder::allow_fs_write()`, and the `fs` feature of the `skathi` crate must be on.';
const RESOLVED =
  "A path is checked as the file it reaches: links are followed, `..` is applied after them, so a link inside an allowed folder that points out of it is refused. On Windows and macOS the part that does not exist yet is compared without regard to case. On Windows a short name is compared as the long one; device names (`CON`, `NUL`), `file:stream`, trailing dots and the `\\\\?\\` and `\\\\.\\` forms are refused; and a network share is reached only through an entry on that share, so no server is contacted for a path the app may not use. The file is opened without following a last link and its real path is checked again, so a link swapped in between does not lead out.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened: `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"ENOTDIR"`, `"EISDIR"`, `"ENOTEMPTY"`, `"EXDEV"`, `"ENOSPC"`, `"EBUSY"`, `"ENOTSUP"` and the rest, the same names on every platform. `osError` is the system\'s own number and `path` the path. A path outside the folders above is `"EFORBIDDEN"`, a `NotAllowedError` whose message names the entry to add.';
const WORKERS =
  "Disk work runs on one of four worker threads and settles the next time the window or worker that made it takes its results (in a window, on the next frame); the JS thread never waits on the disk. Only the path check that needs no disk runs before the call returns.";

const IN_WORKER: Module = {
  worker: true,
  workerNote:
    "There every call settles in the worker, the events of a watch and the chunks of a stream go to the worker that opened them, and the handles, streams and watches a worker opened close when it ends.",
};

export const fs = section("skathi:fs", IN_WORKER, [
  {
    slug: "fs",
    name: "fs",
    kind: "object",
    summary:
      "Files and folders by path: read, write, list, copy, move and remove, inside the app's folders, picked folders and paths sk.config.json allows.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.pathOf(handle: FileSystemHandle): string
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
fs.remove(path: string, options?: { recursive?: boolean; missingOk?: boolean }): Promise<void>
fs.readable(path: string, options?: ReadableOptions): ReadableStream<Uint8Array>
fs.writable(path: string, options?: WritableOptions): WritableStream<Data>
fs.file(path: string): Promise<File>
fs.open(path: string, options?: OpenOptions): Promise<FileHandle>
fs.walk(path: string, options?: WalkOptions): AsyncIterable<DirEntry>
fs.watch(path: string, options?: { recursive?: boolean }): Promise<FileWatcher>`,
    notes: [
      REACH,
      'Call `fs.pathOf(handle)` to use a picked file or folder for this session. It returns the absolute path and grants the same access to that file or the folder and its contents, including `fs.watch()`. Choose `{ mode: "readwrite" }` to edit a folder. After a restart, call `await handle.requestPermission()` during a user gesture on the handle restored from IndexedDB, then call `fs.pathOf()` again.',
      RESOLVED,
      "Whole-file calls hold the file in memory. A large file goes through [`fs.readable()`](/std/fs-readable/) and [`fs.writable()`](/std/fs-writable/), reads and writes at an offset through [`fs.open()`](/std/fs-open/), and a file handed to `fetch` or a decoder through [`fs.file()`](/std/fs-file/). [`fs.walk()`](/std/fs-walk/) goes through a whole tree, and [`fs.watch()`](/std/fs-watch/) hears what changes in one.",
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
      "`RangeError`: a file over 1 GiB given to `readBytes` or `readText` (stream it with `fs.readable()`), or an encoding `skathi:encoding` does not know.",
    ],
    examples: [
      {
        title: "Watch a folder from a button click",
        lang: "ts",
        code: `import { fs } from "skathi:fs";

async function watchProject() {
  const folder = await showDirectoryPicker();
  const watcher = await fs.watch(fs.pathOf(folder), { recursive: true });
  watcher.onchange = (event) => console.log(event.changes);
  return watcher;
}`,
      },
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
    related: ["fs-write", "fs-readable", "fs-open", "fs-walk", "fs-watch", "fs-dirs", "fs-path"],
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
    slug: "fs-readable",
    name: "fs.readable()",
    kind: "function",
    summary: "A file as a stream of chunks, read ahead on a worker, for files too large to hold or to pipe somewhere.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.readable(path: string, options?: ReadableOptions): ReadableStream<Uint8Array>

interface ReadableOptions {
  start?: number      // the first byte; default 0
  end?: number        // the byte after the last one, as Blob.slice() counts
  chunkSize?: number  // up to 1 MiB; default 64 KiB
}`,
    returns: "The stream, at once. The file is opened on a worker at the first read.",
    notes: [
      "Each chunk is a `Uint8Array` over the bytes the worker read, without a copy. A worker reads ahead of what the app has taken, up to 4 MiB (at least 2 chunks, at most 64), one chunk a job so other streams get their turn, and no further, so a file of any size takes the same memory.",
      "On macOS and Linux a device such as `/dev/ttyUSB0` is read on a thread of its own and only 2 chunks ahead, as what is read from it cannot be read again; a chunk is what one read gave, so it may be short. Cancelling the stream ends a read that waits for data within about 100 ms. Each such stream counts against the 256 open handles of [`fs.open()`](/std/fs-open/). On Windows no path reaches a device.",
      "A refused path, a missing file or a folder is the error of the first read. An argument that cannot work (a relative path, `chunkSize` 0 or over 1 MiB, `end` before `start`) throws at once.",
      "Chunks reach JS once a frame. A larger `chunkSize` moves more per frame: use 1 MiB to copy a large file, the default to parse as it comes.",
      "`pipeTo(fs.writable(other))` copies a file in pieces. Writing back to the file being read is refused with `EINVAL` rather than emptying it, as is a chunk that is an [`fs.file()`](/std/fs-file/) of the file written; write with `{ atomic: true }` for that. `(await fs.file(p)).stream().pipeTo(fs.writable(p))` is not caught, as that stream is not this module's: it empties the file before reading it.",
      REACH,
    ],
    edgeCases: [
      "`ENOENT`: the file is not there. `EISDIR`: it is a folder.",
      "`ENOTSUP`: a pipe or a socket. Open one with `fs.open()`.",
    ],
    examples: [
      {
        title: "Count the lines of a large log",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

let lines = 0;
for await (const chunk of fs.readable(Path.join(dirs.logs, "app.log"), { chunkSize: 1 << 20 })) {
  for (const byte of chunk) if (byte === 10) lines++;
}`,
      },
      {
        title: "Save a download to disk",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

const response = await fetch(url);
await response.body!.pipeTo(fs.writable(Path.join(dirs.cache, "model.bin"), { atomic: true }));`,
      },
    ],
    related: ["fs-writable", "fs-file", "fs-open", "fs"],
    aliases: ["createReadStream", "read stream", "ReadableStream", "large file", "stream", "ReadableOptions"],
  },
  {
    slug: "fs-writable",
    name: "fs.writable()",
    kind: "function",
    summary: "A stream that writes its chunks to a file in order, done on close and taken back on abort.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.writable(path: string, options?: WritableOptions): WritableStream<Data>

interface WritableOptions {
  append?: boolean     // add to the end
  atomic?: boolean     // the file appears on close()
  exclusive?: boolean  // EEXIST when the file is there
}`,
    returns:
      "The stream, at once. The file is opened on a worker at the first write, or at `close()` when nothing was written; `abort()` before either leaves the path as it was.",
    notes: [
      "A chunk is anything [`fs.write()`](/std/fs-write/) takes: a string as UTF-8, a typed array, an `ArrayBuffer`, a `NativeBuffer` (lent until its write settles) or a `Blob`.",
      "A write answers once its chunk is taken, while less than 8 MiB waits for the disk; past that it answers when the disk catches up. So a resolved `write()` means the chunk was accepted, not written: `close()` resolving is when everything is. A write that fails rejects the next write, or `close()`, and nothing queued after it is written. A `NativeBuffer` chunk always waits for its own write, since it is lent.",
      "Without options the file is made, or emptied at the first chunk, and written in place. `append` adds to the end. `atomic` writes beside the file and swaps it in on `close()`: until then readers see the old one.",
      "`abort()` takes back what it can: with `atomic` the old file stays as it was, and a file the stream made is removed. What `append` added stays, as something else may have appended after it. A file the stream emptied stays empty, after `abort()` or a failed `close()` alike.",
      "On macOS and Linux a device takes its chunks on a thread of its own, and `abort()` ends a write that waits for it within about 100 ms.",
      "A refused path, a missing folder or `exclusive` with the file there is the error of the first write. A bad argument (a relative path, `append` with `atomic` or `exclusive`) throws at once.",
      REACH,
    ],
    edgeCases: [
      "`EINVAL`: the file is the one an `fs.readable()` stream is reading, or the chunk is an `fs.file()` of it, which a plain write would empty. Write with `atomic`.",
      "`ENOSPC`: the disk is full; with `atomic` the old file is left as it was.",
    ],
    examples: [
      {
        title: "Write a report row by row",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

const writer = fs.writable(Path.join(dirs.documents, "report.csv"), { atomic: true }).getWriter();
for (const row of rows) await writer.write(row.join(",") + "\\n");
await writer.close();`,
      },
    ],
    related: ["fs-readable", "fs-write", "fs"],
    aliases: ["createWriteStream", "write stream", "WritableStream", "pipeTo", "WritableOptions"],
  },
  {
    slug: "fs-file",
    name: "fs.file()",
    kind: "function",
    summary: "A web `File` over a file on disk that reads the disk only when it is read.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.file(path: string): Promise<File>`,
    returns: "A promise of a `File` named after the path's last part, with its type from the extension.",
    notes: [
      "The size and modification time are taken on a worker; no byte is read until the `File` is. It goes wherever a `Blob` does: `fetch` and `FormData` bodies, `Response`, `createImageBitmap`, `ImageDecoder`, `slice()` and `stream()`.",
      "If the file changes after the `File` was made, reading it fails with `NotReadableError`, as a picked file does in a browser.",
      "A file that reports no size but has content, as `/proc` and `/sys` files on Linux do, is read whole when the `File` is made, since its size could not be known otherwise.",
      "Reading the `File` later needs nothing more: the path was checked once, here.",
      REACH,
    ],
    edgeCases: ["`ENOTSUP`: a device, which a `File` cannot stand for. Read it with `fs.open()`."],
    examples: [
      {
        title: "Upload a file without reading it first",
        lang: "ts",
        code: `import { fs } from "skathi:fs";

const body = new FormData();
body.append("file", await fs.file(path));
await fetch(uploadUrl, { method: "POST", body });`,
      },
    ],
    related: ["fs-readable", "fs"],
    aliases: ["File", "Blob", "upload", "FormData", "lazy file"],
  },
  {
    slug: "fs-open",
    name: "fs.open()",
    kind: "function",
    summary:
      "A file kept open for reads and writes at a position of its own or at an offset, devices and pipes included.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.open(path: string, options?: OpenOptions): Promise<FileHandle>

interface OpenOptions {
  read?: boolean       // default true
  write?: boolean
  create?: boolean     // make it when it is not there
  truncate?: boolean   // empty it
  append?: boolean     // every write at the end
  exclusive?: boolean  // EEXIST when it is there
}

interface FileHandle {
  read(length: number, options?: { at?: number }): Promise<Uint8Array>
  write(data: Data, options?: { at?: number }): Promise<number>
  truncate(size: number): Promise<void>
  sync(): Promise<void>
  stat(): Promise<FileInfo>
  close(): Promise<void>
  [Symbol.asyncDispose](): Promise<void>
}`,
    notes: [
      "Without `at` a handle reads and writes at its own position, which moves on; with `at` it reads or writes there and the position stays. `at` with `append` is a `TypeError`: systems disagree on what it would do.",
      "`read` may answer fewer bytes than asked before the end, as a device or a pipe does. Only an empty array is the end.",
      "The calls of one handle run one at a time, in the order made, so a write followed by a read need not wait for the write in between. `close()` settles after the calls before it; calls after it reject.",
      "On macOS and Linux a handle takes a device such as `/dev/ttyUSB0` or a named pipe, which the whole-file calls refuse. Opening one never blocks, and such a handle runs its calls on a thread of its own, so it holds up no other handle or stream. Within the handle a read waits until data comes, and the calls after it wait with it; `close()` ends that wait within about 100 ms, and the read rejects with `EIO`.",
      "Connect the writer of a named pipe before reading from it: with none, a read may answer the end at once rather than wait.",
      "On Windows no path reaches a device or a pipe, so a handle never waits for data; a read from a slow network share runs to its end, and `close()` does not cut it short.",
      "At most 256 handles are open at once; the next `fs.open()` rejects with `EMFILE`. One that is collected unclosed is closed then, but close handles yourself: `await using` does it at the end of the block.",
      REACH,
    ],
    edgeCases: [
      "`ENOENT`: the file is not there and neither `create` nor `exclusive` was given.",
      "`EACCES`: `write` on a handle opened without it, or `read` on one opened with `read: false`.",
      "`ENOTSUP`: a socket, or a pipe opened for writing that nothing reads yet.",
      "`TypeError`: `create`, `truncate` or `exclusive` without `write` or `append`, `truncate` with `append`, or `truncate()` on a handle opened with `append`.",
      "`RangeError`: `read(0)`. `sync()` on a handle that only reads does nothing.",
    ],
    examples: [
      {
        title: "Patch a header in place",
        lang: "ts",
        code: `import { fs } from "skathi:fs";

await using file = await fs.open(path, { write: true });
const header = await file.read(16, { at: 0 });
header[4] = version;
await file.write(header, { at: 0 });`,
      },
      {
        title: "Talk to a serial device on Linux",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "fs": { "write": [{ "linux": "/dev/ttyUSB0" }] } }. The port keeps the settings it already has, and the read waits until the device answers, so a timer closes the port if it does not, and the read rejects with `EIO`. A second `close()` does nothing. For a serial port, [`serial.open()`](/std/serial-open/) is the better way: it sets the speed and framing, reads with a timeout, keeps the port to this app and works on Windows too.',
        code: `import { fs } from "skathi:fs";

const port = await fs.open("/dev/ttyUSB0", { write: true });
const timeout = setTimeout(() => port.close(), 2000);
try {
  await port.write("STATUS\\n");
  const reply = new TextDecoder().decode(await port.read(256));
  console.log(reply);
} finally {
  clearTimeout(timeout);
  await port.close();
}`,
      },
    ],
    related: ["fs-readable", "fs"],
    aliases: [
      "FileHandle",
      "open",
      "fd",
      "file descriptor",
      "pread",
      "pwrite",
      "seek",
      "device",
      "serial",
      "OpenOptions",
    ],
  },
  {
    slug: "fs-walk",
    name: "fs.walk()",
    kind: "function",
    summary: "Every entry under a folder, depth first, without following links, optionally filtered by a glob.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.walk(path: string, options?: WalkOptions): AsyncIterable<DirEntry>

interface WalkOptions {
  glob?: string | string[]  // matched against the path from the folder, with "/"
  depth?: number            // levels to go down; 1 is the folder's own entries
}`,
    notes: [
      "Entries come in batches of 256 read on a worker, each folder by name, a folder before what it holds. The folder itself is not an entry.",
      'A link is an entry with `kind: "symlink"` and is never entered, whatever it points at; on Windows a junction is a link too. Decide yourself whether to follow one.',
      "`glob` keeps the entries whose path from the folder matches, written with `/` on every platform and the syntax of [`Glob`](/std/glob/), case-sensitive on every platform: `*.jpg` does not match `PHOTO.JPG`. A pattern starting with `!` drops what it matches. The whole tree is still walked, a folder dropped with `!dir/**` too: limit it with `depth`.",
      "A folder inside one of the host's own folders or outside what the app may read, one the system will not open (`EACCES`, `EPERM`), one that went away, and one swapped for a link after it was listed are listed but not entered. A name that is not text is left out.",
      "Leaving a `for await` early stops the walk.",
      REACH,
    ],
    edgeCases: [
      "`ENOENT`, `ENOTDIR` or `EFORBIDDEN` for the folder itself reject the first step; any other failure to read a folder in the tree rejects the step after the entries gathered before it.",
      "`RangeError`: a glob that does not parse.",
    ],
    examples: [
      {
        title: "Find the images in a folder tree",
        lang: "ts",
        code: `import { fs } from "skathi:fs";

const images: string[] = [];
for await (const entry of fs.walk(folder, { glob: ["**/*.{png,jpg,jpeg,PNG,JPG,JPEG}", "!**/thumbnails/**"] })) {
  if (entry.kind === "file") images.push(entry.path);
}`,
      },
    ],
    related: ["fs", "fs-readable", "fs-watch"],
    aliases: ["walk", "readdir recursive", "glob", "find", "tree", "WalkOptions"],
  },
  {
    slug: "fs-watch",
    name: "fs.watch()",
    kind: "function",
    summary: "Changes to a folder, a folder tree or one file, in batches, as events or through `for await`.",
    syntax: `${importLine("skathi:fs", "fs")}

fs.watch(path: string, options?: { recursive?: boolean }): Promise<FileWatcher>

interface FileWatcher extends EventTarget, AsyncIterable<FileChange[]> {
  onchange: ((event: Event & { changes: FileChange[] }) => void) | null
  onerror: ((event: Event & { error: FileSystemError; message: string }) => void) | null
  close(): void
  [Symbol.dispose](): void
}

interface FileChange {
  kind: "created" | "modified" | "removed" | "renamed" | "rescan"
  path: string
  from?: string  // the old path of a "renamed"
}`,
    notes: [
      "The promise resolves once the system watch is set: a change made after that is reported, or covered by a `rescan`. Changes come in batches gathered over 50 ms: repeats of one path become one change, a file made and removed within the batch is left out, and one removed and made again is `modified`. Batches wait for the first listener or `next()`, so setting `onchange` right after the `await` misses none.",
      '`"rescan"` names a path whose changes were not all kept, as when a burst outruns the system or this module: read that path again. It is a folder, the watched folder, or the watched file of a single-file watch. It is never left out silently. A path that JS strings cannot hold exactly (a name that is not valid UTF-8 or UTF-16) is not reported; its folder comes as a `rescan` instead.',
      "Every path is checked as the calls above check it. Each batch is checked with the permissions of that moment. A change outside what the app may read, or inside one of the host's own folders, is never delivered, and the `from` of a rename from such a place is left out. When the watched path itself is no longer allowed, an `EFORBIDDEN` error ends the watcher. Paths start with the path given to `watch`, with the platform's separators: on Windows `C:/data/notes` is reported as `C:\\data\\notes`.",
      "`recursive` watches the folders under it too, and does not follow links into others. A folder that appears in it, made or moved in, is listed once it is reported, and what it holds comes as `created`, since no system reports what a folder moved in holds and Linux misses what is put in a new folder at once. Past 4096 entries looked at in one batch, the watched folder comes as a `rescan` instead, and a folder that cannot be listed whole comes as a `rescan` of that folder. While a folder fills, a file may come as `created` twice.",
      "A file is watched through its folder, by name, so it outlives an atomic save such as `fs.write(path, data, { atomic: true })`, whose temporary file never shows. Removing the file does not close the watcher; it reports `removed`, then `created` or `modified` when the file comes back. The file is reported by the path given, also when that path is a link; a save that replaces the link itself is not seen, since the folder watched is the one the link leads to. Removing, renaming or moving the watched folder, or the folder of a watched file, reports `removed` for the path given and closes the watcher, and nothing from the folder's new place is delivered. Windows does not report a rename of the watched folder itself: the watcher learns of it at the next change in it.",
      "At most 64 watchers are open at once; the next `fs.watch()` rejects with `EMFILE`. `close()`, `using` and leaving a `for await` free the watcher's place at once and stop its changes; the system watch goes a moment later. A watcher with no listener and no pending `next()` is closed when it is collected, and a reload of the page closes them all.",
      "On Windows a watch holds its folder open: the folder itself can still be renamed or removed, but a folder above it cannot be renamed or moved until the watcher is closed.",
      "On Linux each folder of a recursive watch takes one of the user's inotify watches. Running out rejects with `ENOSPC`, whose message names the setting to raise: `fs.inotify.max_user_watches`. `/proc`, `/sys` and other virtual file systems report no changes.",
      'On macOS a rename comes as `"removed"` of the old path and `"created"` of the new one, and a change soon after a file is made may come as `"created"` again. The system sends a path\'s earlier changes again with a new one, so there a batch ends each path as the disk has it: `"removed"` when it is gone, which may also name a file made and removed within the batch.',
      "On a network share, changes made by other machines arrive only where the server reports them; a share that does not is quiet.",
      REACH,
    ],
    edgeCases: [
      "`ENOENT`: the path is not there. `EFORBIDDEN`: it is outside what the app may read.",
      "`EMFILE`: 64 watchers are open; close one, or use `using`.",
      "`ENOSPC` on Linux: the system ran out of inotify watches.",
      "A failure after the watch is set comes as an `error` event; when the system stopped watching, the watcher is closed after it. For an iterator it rejects the pending `next()` and closes the watcher, since `for await` does not call `return()` after an error.",
    ],
    examples: [
      {
        title: "Reload settings when they change on disk",
        lang: "ts",
        code: `import { dirs, fs, Path } from "skathi:fs";

const file = Path.join(dirs.config, "settings.json");
const watcher = await fs.watch(file);
watcher.onchange = async (event) => {
  if (event.changes.some((c) => c.kind !== "removed")) apply(JSON.parse(await fs.readText(file)));
};`,
      },
      {
        title: "Follow a project folder until the view closes",
        lang: "ts",
        note: "In a component's setup; the loop runs on its own, and closing the watcher ends it however quiet the folder is.",
        code: `import { fs, type FileWatcher } from "skathi:fs";
import { onUnmounted, ref } from "vue";

const failure = ref<Error | null>(null);
let watcher: FileWatcher | undefined;
let unmounted = false;
onUnmounted(() => {
  unmounted = true;
  watcher?.close();
});

async function follow() {
  watcher = await fs.watch(folder, { recursive: true });
  if (unmounted) return watcher.close();
  for await (const changes of watcher) {
    for (const change of changes) {
      if (change.kind === "rescan") await reloadTree(change.path);
      else updateEntry(change);
    }
  }
}
follow().catch((e: Error) => (failure.value = e));`,
      },
    ],
    related: ["fs", "fs-walk"],
    aliases: [
      "watch",
      "FileWatcher",
      "FileChange",
      "file watcher",
      "inotify",
      "FSEvents",
      "ReadDirectoryChangesW",
      "chokidar",
    ],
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
