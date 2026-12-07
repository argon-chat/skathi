import { dirs, fs, Path, type FileHandle } from "skathi:fs";
import { Process } from "skathi:process";
import type { Held } from "./messages";

declare const self: DedicatedWorkerGlobalScope<null, Held>;

const kept: [FileHandle, Process][] = [];

self.onmessage = async () => {
  const folder = Path.join(dirs.data, "workers-io-held");
  await fs.createDir(folder, { recursive: true });
  const path = Path.join(folder, "held.txt");
  const handle = await fs.open(path, { write: true, create: true });
  await handle.write("held by a worker");
  const child = Process.spawn("bun", ["-e", "setTimeout(() => {}, 120000)"], { stdout: "ignore", stderr: "ignore" });
  kept.push([handle, child]);
  self.postMessage({ pid: child.pid, path });
};
