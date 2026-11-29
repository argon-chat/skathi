import type { NativeBuffer } from "./memory";
import { pathRules, type PathApi } from "./fs-path";

export type { PathApi } from "./fs-path";

/** What `write` and `append` take. A `NativeBuffer` is detached until the call settles. */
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
  /** The whole file, up to 1 GiB. */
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
