import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { WORK_DIR } from "../src/dist";

export const miniHost = process.platform === "win32" && process.arch === "x64" && process.env.SK_MINI_HOST;

export function miniWorkDir() {
  mkdirSync(WORK_DIR, { recursive: true });
  return mkdtempSync(join(WORK_DIR, "mini-"));
}

export async function removeMiniWorkDir(work: string) {
  const { until } = await import("./_edited-app");
  await until("Windows to release the mini executable", async () => {
    try {
      rmSync(work, { recursive: true, force: true });
      return true;
    } catch (error) {
      if (!(error instanceof Error && "code" in error && error.code === "EPERM")) throw error;
      return false;
    }
  });
}

export async function build(work: string, name: string, target: string, mode?: "debug" | "release") {
  const { buildApp } = await import("../../cli/cli/build-app");
  const { exe, host, native } = await buildApp({ target, mini: true, mode, out: join(work, name) });
  if (!exe || !host || !native || native.container) throw Error(`Missing embedded mini image for ${name}`);
  return { out: exe, host: host.exe, manifest: native.manifest };
}
