import { spawn } from "node:child_process";
import { once } from "node:events";
import { hasExited, killTree } from "../src/reap";

// Instance forwarding and the devtools handshake both happen before the first frame.
export async function withFirstFrame(
  exe: string,
  env: NodeJS.ProcessEnv,
  check: (pid: number) => void | Promise<void>,
) {
  const child = spawn(exe, [], {
    windowsHide: true,
    env: { ...env, SK_PERF: "1", SK_OWNER_PID: String(process.pid), SK_WINDOW_FOCUS: "never" },
    detached: process.platform !== "win32",
    stdio: ["ignore", "pipe", "pipe"],
  });
  child.stdout.resume();
  let log = "";
  const deadline = Date.now() + 20_000;
  child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
    log += chunk;
  });
  try {
    await once(child, "spawn");
    while (!log.includes("[sk-perf] boot->first-frame")) {
      if (hasExited(child) || Date.now() >= deadline) throw new Error(`${exe} did not reach its first frame\n${log}`);
      await Bun.sleep(25);
    }
    if (!child.pid || hasExited(child)) throw new Error(`${exe} exited at startup\n${log}`);
    await check(child.pid);
  } finally {
    killTree(child);
    if (child.pid && !hasExited(child)) await once(child, "exit");
  }
}
