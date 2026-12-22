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

const inodeOf = (dir: string): number | null => {
  try {
    return statSync(dir).ino;
  } catch {
    return null;
  }
};

/**
 * Calls `event` with the name of what changed in `dir`, or null when anything in it may have. While `dir` does not
 * exist, its nearest folder that does is watched for it.
 */
export function watchFolder(
  dir: string,
  event: (name: string | null) => void,
  options: { recursive?: boolean; onError?: ((error: unknown) => void) | undefined } = {},
): Watch {
  let watchers: FSWatcher[] = [];
  let at: string | null = null;
  let inode: number | null = null;

  const stop = () => {
    for (const watcher of watchers) watcher.close();
    watchers = [];
  };
  const open = (folder: string, recursive: boolean, heard: (name: string | null) => void) => {
    const group = watchers;
    try {
      const watcher = watch(folder, { recursive }, (_event, name) => {
        if (group === watchers) heard(name === null ? null : String(name));
      });
      watcher.on("error", () => {
        if (group !== watchers) return;
        stop();
        if (inodeOf(folder) === null) refresh();
      });
      group.push(watcher);
    } catch (e) {
      options.onError?.(e);
    }
  };
  const refresh = () => {
    if (closed) return;
    let next = dir;
    while (!existsSync(next) && dirname(next) !== next) next = dirname(next);
    const id = inodeOf(next);
    if (watchers.length && next === at && id === inode) return;
    const before = at;
    stop();
    at = next;
    inode = id;
    if (next === dir) {
      open(dir, options.recursive === true, (name) => {
        const group = watchers;
        refresh();
        if (group === watchers) event(name);
      });
      // Renaming a folder on Windows tells only the watch of its parent.
      open(dirname(dir), false, (name) => {
        if (name === null || name === basename(dir)) refresh();
      });
    } else open(next, false, refresh);
    if (before !== null && (before === dir || next === dir)) event(null);
  };

  let closed = false;
  refresh();
  return {
    refresh,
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
