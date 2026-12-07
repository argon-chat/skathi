import { dirs, fs, Path, type FileHandle } from "skathi:fs";
import { Process } from "skathi:process";
import type { Held } from "./messages";

declare const self: DedicatedWorkerGlobalScope<null, Held>;

const kept: FileHandle[] = [];

/** Writes its pid where the worker can read it, then waits; `exec` keeps no object that would end it. */
const SLEEPER =
  "require('fs').writeFileSync(process.env.HELD_PID_FILE, String(process.pid)); setTimeout(() => {}, 120000)";

self.onmessage = async () => {
  const folder = Path.join(dirs.data, "workers-io-held");
  await fs.createDir(folder, { recursive: true });
  const path = Path.join(folder, "held.txt");
  const handle = await fs.open(path, { write: true, create: true });
  await handle.write("held by a worker");
  kept.push(handle);
  const pidFile = Path.join(folder, "pid.txt");
  await fs.remove(pidFile, { missingOk: true });
  Process.exec("sleeper", ["-e", SLEEPER], { env: { HELD_PID_FILE: pidFile } }).catch(() => {});
  let pid = "";
  for (const end = Date.now() + 10_000; !pid && Date.now() < end; await new Promise<void>((r) => setTimeout(r, 50))) {
    pid = await fs.readText(pidFile).catch(() => "");
  }
  self.postMessage({ pid: Number(pid), path });
};
