/** A blob format: SPIR-V for Vulkan, DXIL for DX12, a metallib for Metal. */
export type Backend = "spirv" | "dxil" | "metallib";

export const BACKEND: Record<Backend, { ext: string; name: string; api: string }> = {
  spirv: { ext: "spv", name: "SPIR-V", api: "Vulkan" },
  dxil: { ext: "dxil", name: "DXIL", api: "DX12" },
  metallib: { ext: "metallib", name: "metallib", api: "Metal" },
};

export const BACKENDS = Object.keys(BACKEND) as readonly Backend[];

/**
 * The blobs `sk build` makes for a target platform by default: those its host runs. Metallibs only on a Mac, the one
 * system with the Metal toolchain.
 */
export const platformBackends = (platform: string, host: string = process.platform): Backend[] =>
  platform === "linux"
    ? ["spirv"]
    : platform === "windows"
      ? ["dxil"]
      : platform === "macos" && host === "darwin"
        ? ["metallib"]
        : [];

/** The blobs to build, and whether they were asked for rather than a platform's default. */
export interface BlobBackends {
  backends: Backend[];
  asked: boolean;
}

/**
 * The blobs to build: `defaults`, unless `SK_SHADER_BLOBS` (or the flag that passes it on) says otherwise:
 * `0` for none, or a list such as `spirv,dxil`. `sk dev` builds none by default, so a save recompiles only the WGSL.
 */
export function shaderBackends(defaults: readonly Backend[], env = process.env.SK_SHADER_BLOBS): BlobBackends {
  const text = env?.trim().toLowerCase();
  if (text === undefined || text === "") return { backends: [...defaults], asked: false };
  if (text === "0" || text === "off" || text === "none") return { backends: [], asked: true };
  const named = text.split(",").map((s) => s.trim());
  const unknown = named.filter((n) => !(BACKENDS as readonly string[]).includes(n));
  if (unknown.length) {
    throw new Error(
      `SK_SHADER_BLOBS=${env}: ${unknown.join(", ")} ${unknown.length > 1 ? "are" : "is"} not a blob format; ` +
        `set it to 0, or to a list of ${BACKENDS.join(", ")}`,
    );
  }
  return { backends: BACKENDS.filter((b) => named.includes(b)), asked: true };
}
