import type { NativeBuffer } from "./memory";
import { pathRules, type PathApi } from "./fs-path";

export type { PathApi } from "./fs-path";

/** What `write`, `append`, `writable` and `FileHandle.write` take. A `NativeBuffer` is detached until the call settles. */
export type Data = string | BufferSource | NativeBuffer | Blob;

export interface WriteOptions {
  /** A file beside the target, synced, then swapped in: no reader sees half of it. Default `false`. */
  atomic?: boolean;
  /** Rejects with `EEXIST` when the file is already there. */
  exclusive?: boolean;
  /** Synced to the disk before the promise settles; `atomic` always is. */
  sync?: boolean;
  /** For a string; default `"utf-8"`. The labels `skathi:encoding` knows. */
  encoding?: string;
}

export interface AppendOptions {
  encoding?: string;
  sync?: boolean;
}

export interface ReadTextOptions {
  /** Default `"utf-8"`; a byte order mark of the encoding is dropped. */
  encoding?: string;
  /** Rejects on bytes that do not decode instead of putting U+FFFD in their place. */
  fatal?: boolean;
}

export type EntryKind = "file" | "directory" | "symlink" | "other";

export interface DirEntry {
  readonly name: string;
  readonly path: string;
  /** A link is `"symlink"`, whatever it points at. */
  readonly kind: EntryKind;
}

export interface FileInfo {
  readonly kind: EntryKind;
  readonly size: number;
  readonly modified: Date;
  /** `null` where the file system does not keep it. */
  readonly created: Date | null;
  readonly accessed: Date | null;
  readonly readonly: boolean;
}

export interface DiskSpace {
  readonly total: number;
  readonly free: number;
  /** What this user may still write. */
  readonly available: number;
}

export interface ReadableOptions {
  /** The first byte read. Default 0. */
  start?: number;
  /** The byte after the last one read, as `Blob.slice()` counts. Default the end of the file. */
  end?: number;
  /** Bytes in a chunk, up to 1 MiB. Default 64 KiB. */
  chunkSize?: number;
}

export interface WritableOptions {
  /** Adds to the end, making the file if it is not there. Takes neither `atomic` nor `exclusive`. */
  append?: boolean;
  /** The file appears in place on `close()`; `abort()` leaves the old one. */
  atomic?: boolean;
  /** Errors with `EEXIST` when the file is already there. */
  exclusive?: boolean;
}

export interface OpenOptions {
  /** Default `true`. */
  read?: boolean;
  write?: boolean;
  /** Makes the file when it is not there; needs `write` or `append`. */
  create?: boolean;
  /** Empties the file; needs `write`. */
  truncate?: boolean;
  /** Every write goes to the end. */
  append?: boolean;
  /** Rejects with `EEXIST` when the file is already there; makes it otherwise. */
  exclusive?: boolean;
}

/** A file kept open. Calls run one at a time in the order made. */
export interface FileHandle {
  /**
   * Up to `length` bytes from the handle's position, or from `at` without moving it. Fewer may come
   * back before the end, as from a device; an empty array is the end.
   */
  read(length: number, options?: { at?: number }): Promise<Uint8Array>;
  /** Writes all of `data` at the handle's position, or at `at`; answers the bytes written. */
  write(data: Data, options?: { at?: number }): Promise<number>;
  /** A `TypeError` on a handle opened with `append`. */
  truncate(size: number): Promise<void>;
  /** Puts what was written on the disk; does nothing on a handle that only reads. */
  sync(): Promise<void>;
  stat(): Promise<FileInfo>;
  /** Settles after the calls made before it; a second close does nothing. */
  close(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
}

export interface WatchOptions {
  /** Folders under it too. On Linux each folder takes one of the system's inotify watches. */
  recursive?: boolean;
}

/** `rescan`: changes under `path` were not all kept; read it again. */
export type FileChangeKind = "created" | "modified" | "removed" | "renamed" | "rescan";

export interface FileChange {
  readonly kind: FileChangeKind;
  /** Starts with the path given to `watch`, with the platform's separators (`\` on Windows). */
  readonly path: string;
  /** The old path of a `renamed`, when the system named it and the app may read it. */
  readonly from?: string;
}

export interface FileChangeEvent extends Event {
  readonly changes: FileChange[];
}

export interface FileWatchErrorEvent extends Event {
  readonly error: FileSystemError;
  readonly message: string;
}

/**
 * Changes in batches, as `change` events or through `for await`. Kept alive while it has a listener
 * or a pending `next()`; closed when collected without either. An error ends a `for await` and closes it.
 */
export interface FileWatcher extends EventTarget, AsyncIterable<FileChange[]> {
  onchange: ((event: FileChangeEvent) => void) | null;
  onerror: ((event: FileWatchErrorEvent) => void) | null;
  /** Lets the system's watch go; a second close does nothing. */
  close(): void;
  [Symbol.dispose](): void;
}

export interface WalkOptions {
  /**
   * Keeps the entries whose path from the walked folder, with `/` between names, matches, case
   * included; a pattern starting with `!` drops what it matches. The whole tree is still walked,
   * folders dropped by `!` too.
   */
  glob?: string | string[];
  /** Levels below the folder to go: 1 is its own entries. Default all. */
  depth?: number;
}

/**
 * Rejects with an `Error` whose `code` says what happened (`"ENOENT"`, `"EEXIST"`, …; `"EFORBIDDEN"`
 * when the path is outside the app's folders and "permissions.fs"), `osError` the system's number and
 * `path` the path.
 */
export interface FileSystemError extends Error {
  readonly code: string;
  readonly osError?: number;
  readonly path?: string;
}

export interface FileSystem {
  /** The absolute path, with the handle's access for this session. */
  pathOf(handle: FileSystemHandle): string;
  /** The whole file, up to 1 GiB; stream a larger one with `readable`. */
  readBytes(path: string): Promise<Uint8Array>;
  readText(path: string, options?: ReadTextOptions): Promise<string>;
  /** Makes the file or replaces what is in it; the folder must be there. */
  write(path: string, data: Data, options?: WriteOptions): Promise<void>;
  /** Adds to the end, making the file if it is not there. */
  append(path: string, data: Data, options?: AppendOptions): Promise<void>;
  /** One level, by name. A name that is not text is left out. */
  list(path: string): Promise<DirEntry[]>;
  createDir(path: string, options?: { recursive?: boolean }): Promise<void>;
  /** A file, or with `directory` a folder, with a name no one else has in `dirs.temp`; answers its path. */
  createTemp(options?: { directory?: boolean; prefix?: string; suffix?: string }): Promise<string>;
  /** Of what a link points at, or with `followLinks: false` of the link itself. */
  stat(path: string, options?: { followLinks?: boolean }): Promise<FileInfo>;
  /** `false` only when the path is not there; a path outside the permissions rejects. */
  exists(path: string): Promise<boolean>;
  readLink(path: string): Promise<string>;
  /** The path with every link and `..` resolved. */
  realPath(path: string): Promise<string>;
  space(path: string): Promise<DiskSpace>;
  /** A link is renamed, not what it points at. Across volumes it rejects with `EXDEV`. */
  rename(from: string, to: string, options?: { overwrite?: boolean }): Promise<void>;
  /** A folder needs `recursive`, and stops with `ENOTSUP` at a link inside it. */
  copy(from: string, to: string, options?: { overwrite?: boolean; recursive?: boolean }): Promise<void>;
  /** A link is removed, not what it points at; `recursive` never follows one. */
  remove(path: string, options?: { recursive?: boolean; missingOk?: boolean }): Promise<void>;
  /**
   * The file a chunk at a time, read ahead on a worker. A refused or missing file errors the first
   * read; a bad argument throws.
   */
  readable(path: string, options?: ReadableOptions): ReadableStream<Uint8Array>;
  /**
   * Writes chunks as they come, up to 8 MiB behind the disk: a write resolves once its chunk is
   * taken, `close()` once all are written. Nothing is opened before the first write or `close()`.
   * A refused path or `exclusive` errors the first write; a bad argument throws.
   */
  writable(path: string, options?: WritableOptions): WritableStream<Data>;
  /** A `File` that reads the disk only when read: for `fetch`, `FormData`, decoders, `slice()`. */
  file(path: string): Promise<File>;
  /** A file kept open for reads and writes at offsets; a device or a pipe too. At most 256 at once. */
  open(path: string, options?: OpenOptions): Promise<FileHandle>;
  /** The tree under a folder, depth first, by name. A link is an entry, never entered. */
  walk(path: string, options?: WalkOptions): AsyncIterable<DirEntry>;
  /**
   * Resolves once the system watch is set. Later changes come in batches, folded: a file made and
   * removed within one batch gives nothing. A `rescan` names a path to read again. At most 64 at
   * once.
   */
  watch(path: string, options?: WatchOptions): Promise<FileWatcher>;
}

/** The app's folders, read and written without a permission, and the user's, which need one. */
export interface Dirs {
  readonly data: string;
  readonly config: string;
  /** What can be lost. */
  readonly cache: string;
  readonly logs: string;
  /** This app's temporary files; the host does not clear it. */
  readonly temp: string;
  readonly home: string;
  readonly documents: string;
  readonly downloads: string;
  readonly desktop: string;
}

declare const __sk_std: {
  fs: { fs: FileSystem; dirs: Dirs };
  os: { readonly platform: "win32" | "darwin" | "linux" };
};

export const fs: FileSystem = __sk_std.fs.fs;
export const dirs: Dirs = __sk_std.fs.dirs;
/** Path strings by the rules of this platform; on Windows `/` and `\` both separate. */
export const Path: PathApi = pathRules(__sk_std.os.platform === "win32");
