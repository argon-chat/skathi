import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ShaderCompilerError } from "./redslangc";

export const apple = {
  macos: ["macosx", "-mmacosx-version-min=12.0"],
  ios: ["iphoneos", "-mios-version-min=15.0"],
  simulator: ["iphonesimulator", "-mios-simulator-version-min=15.0"],
} as const;
export type Apple = keyof typeof apple;

/** Compile one Metal library for the selected SDK and deployment target. */
export function metallib(platform: Apple, source: string): Buffer {
  const [sdk, min] = apple[platform];
  const dir = mkdtempSync(join(tmpdir(), "sk-metal-"));
  const run = (...args: string[]) => {
    const result = spawnSync("xcrun", ["-sdk", sdk, ...args], { cwd: dir, encoding: "utf8", windowsHide: true });
    if (result.error || result.status !== 0) {
      const reason = result.error?.message ?? (result.stderr.trim() || `exit ${result.status}`);
      throw new ShaderCompilerError(
        `xcrun -sdk ${sdk} ${args[0]} failed: ${reason}\nInstall Xcode with the Metal Toolchain to compile ${platform} shaders.`,
      );
    }
  };
  try {
    writeFileSync(join(dir, "shader.metal"), source);
    run("metal", min, "-c", "shader.metal", "-o", "shader.air");
    run("metallib", "shader.air", "-o", "shader.metallib");
    return readFileSync(join(dir, "shader.metallib"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
