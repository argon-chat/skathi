import { renameSync, rmSync, writeFileSync } from "node:fs";

/** Windows refuses a rename onto a file that another process is replacing at that moment. */
const BUSY = new Set(["EPERM", "EACCES", "EBUSY"]);
const RETRY_MS = 1000;

/** Replaces `path` as a whole: a reader, or another builder of the same folder, never meets a part of it. */
export function writeAtomic(path: string, data: string | Uint8Array) {
  const tmp = `${path}.${process.pid}.tmp`;
  writeFileSync(tmp, data);
  for (const end = Date.now() + RETRY_MS; ; Bun.sleepSync(5)) {
    try {
      renameSync(tmp, path);
      return;
    } catch (e) {
      const busy = process.platform === "win32" && BUSY.has((e as NodeJS.ErrnoException).code ?? "");
      if (busy && Date.now() < end) continue;
      rmSync(tmp, { force: true });
      throw e;
    }
  }
}
