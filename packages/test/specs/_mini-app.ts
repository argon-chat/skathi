import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { WORK_DIR } from "../src/dist";

export const miniSupported =
  ((process.platform === "win32" || process.platform === "linux") && process.arch === "x64") ||
  (process.platform === "darwin" && process.arch === "arm64");
export const miniPlatform =
  process.platform === "darwin" ? "macos" : process.platform === "linux" ? "linux" : "windows";
export const miniHost = miniSupported && process.env.SK_MINI_HOST;

export function miniWorkDir() {
  mkdirSync(WORK_DIR, { recursive: true });
  return mkdtempSync(join(WORK_DIR, "mini-"));
}

export async function removeMiniWorkDir(work: string) {
  const { until } = await import("./_edited-app");
  await until("the operating system to release the Mini executable", async () => {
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
  const { exe, host, native } = await buildApp({ target, aot: true, mode, out: join(work, name) });
  if (!exe || !host || !native || Boolean(native.container) !== (miniPlatform === "macos"))
    throw Error(`Missing packaged Mini image for ${name}`);
  return { out: exe, host: host.exe, manifest: native.manifest };
}
