import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { cacheRoot } from "../host";
import { sha256 } from "../host-fetch";
import type { PackageLog } from "./types";

export interface PinnedFile {
  /** In messages: `the AppImage runtime 20251108 (x86_64)`. */
  what: string;
  url: string;
  sha256: string;
  size: number;
  /** Path parts under the cache folder, beside the hosts. */
  cache: string[];
  /** What to do without a network, after "set ". */
  offline: string;
}

/** The bytes of a release file `sk package` needs, from the cache or downloaded; only what matches the pin is used. */
export async function pinnedFile(pin: PinnedFile, log: PackageLog): Promise<Uint8Array<ArrayBuffer>> {
  const cached = join(dirname(cacheRoot()), ...pin.cache);
  if (existsSync(cached)) {
    const bytes = new Uint8Array(readFileSync(cached));
    if (sha256(bytes) === pin.sha256) return bytes;
  }
  if (process.env.SK_HOST_OFFLINE === "1") {
    throw new Error(`SK_HOST_OFFLINE=1 and ${pin.what} is not cached: set ${pin.offline}`);
  }
  log.info(`downloading ${pin.what}`);
  const res = await fetch(pin.url, { headers: { "User-Agent": "skathi-cli" } });
  if (!res.ok) throw new Error(`downloading ${pin.url}: HTTP ${res.status}`);
  const bytes = new Uint8Array(await res.arrayBuffer());
  if (bytes.length !== pin.size || sha256(bytes) !== pin.sha256) {
    throw new Error(`${pin.url} does not match its pinned sha256; nothing was cached`);
  }
  mkdirSync(dirname(cached), { recursive: true });
  writeFileSync(`${cached}.partial`, bytes);
  rmSync(cached, { force: true });
  renameSync(`${cached}.partial`, cached);
  return bytes;
}
