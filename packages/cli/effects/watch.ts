// The dev loop's watches of shader files: of folders that may not exist yet, and that a checkout or an editor
// deletes and creates again.

import { existsSync, type FSWatcher, statSync, unwatchFile, watch, watchFile } from "node:fs";
import { basename, dirname } from "node:path";
import { samePath } from "./common/text";

export interface Watch {
  /** Watches again what was created or replaced since without an event. */
  refresh(): void;
  close(): void;
}

/** Tells a folder from one created in its place, which can get the same inode number. */
const identityOf = (dir: string): string | null => {
  try {
    const { ino, birthtimeMs } = statSync(dir);
    return `${ino} ${birthtimeMs}`;
  } catch {
    return null;
  }
};

/**
 * Calls `event` with the name of what changed in `dir`, or null when anything in it may have; `renamed` when it was
 * created, deleted or renamed. While `dir` does not exist, its nearest folder that does is watched for it.
 */
export function watchFolder(
  dir: string,
  event: (name: string | null, renamed: boolean) => void,
  options: { recursive?: boolean; onError?: ((error: unknown) => void) | undefined } = {},
): Watch {
  let watchers: FSWatcher[] = [];
  let at: string | null = null;
  let identity: string | null = null;

  const stop = () => {
    for (const watcher of watchers) watcher.close();
    watchers = [];
  };
  const open = (folder: string, recursive: boolean, heard: (name: string | null, renamed: boolean) => void) => {
    const group = watchers;
    try {
      const watcher = watch(folder, { recursive }, (what, name) => {
        if (group === watchers) heard(name === null ? null : String(name), what === "rename");
      });
      watcher.on("error", () => {
        if (group !== watchers) return;
        stop();
        if (identityOf(folder) === null) refresh();
      });
      group.push(watcher);
    } catch (e) {
      options.onError?.(e);
    }
  };
  /** `replaced`: an event says `dir` is another folder now. Its identity cannot tell when both were created within one tick of the file clock. */
  const refresh = (replaced = false) => {
    if (closed) return;
    let next = dir;
    while (!existsSync(next) && dirname(next) !== next) next = dirname(next);
    const id = identityOf(next);
    if (!replaced && watchers.length && next === at && id === identity) return;
    const before = at;
    stop();
    at = next;
    identity = id;
    if (next === dir) {
      open(dir, options.recursive === true, (name, renamed) => {
        const group = watchers;
        refresh(renamed && name === basename(dir));
        if (group === watchers) event(name, renamed);
      });
      // Renaming a folder on Windows tells only the watch of its parent.
      open(dirname(dir), false, (name, renamed) => {
        if (name === null || name === basename(dir)) refresh(renamed && name !== null);
      });
    } else open(next, false, () => refresh());
    if (before !== null && (before === dir || next === dir)) event(null, true);
  };

  let closed = false;
  refresh();
  return {
    refresh: () => refresh(),
    close() {
      closed = true;
      stop();
    },
  };
}

export interface FileWatch extends Watch {
  add(file: string): void;
}

/** Recursive notifications can miss the first edit on macOS and edits on WSL mounts. */
export const POLLS = process.platform === "darwin" || !!process.env.WSL_INTEROP;

/** Calls `changed` when a file that was added changes, is created or deleted, or may have. `covered` folders are watched elsewhere. */
export function watchFiles(
  changed: (file: string) => void,
  options: { covered: (dir: string) => boolean; onError?: (error: unknown) => void },
): FileWatch {
  const files = new Set<string>();
  const folders = new Map<string, { names: Set<string>; watch: Watch }>();
  return {
    add(file) {
      if (files.has(file)) return;
      files.add(file);
      if (POLLS) watchFile(file, { interval: 2000 }, () => changed(file));
      const dir = dirname(file);
      if (options.covered(dir)) return;
      const name = basename(file).toLowerCase();
      const known = folders.get(dir);
      if (known) {
        known.names.add(name);
        return;
      }
      const names = new Set([name]);
      const event = (what: string | null) => {
        if (what === null || names.has(what.toLowerCase())) changed(file);
      };
      folders.set(dir, { names, watch: watchFolder(dir, event, { onError: options.onError }) });
    },
    refresh() {
      for (const folder of folders.values()) folder.watch.refresh();
    },
    close() {
      if (POLLS) for (const file of files) unwatchFile(file);
      for (const folder of folders.values()) folder.watch.close();
    },
  };
}

/** Whether `files` has `path`, however it is spelled. */
export const hasPath = (files: Iterable<string>, path: string): boolean => {
  const wanted = samePath(path);
  for (const file of files) if (samePath(file) === wanted) return true;
  return false;
};

/** Whether one of `files` is in the folder `dir` or below it. */
export const hasPathIn = (files: Iterable<string>, dir: string): boolean => {
  const start = `${samePath(dir)}/`;
  for (const file of files) if (samePath(file).startsWith(start)) return true;
  return false;
};
