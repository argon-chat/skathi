import type { Problem } from "../common/problem";
import type { Locator } from "./locate";
import type { Pass } from "./lower";
import type { Reflection, WgslReflection } from "./reflection";
import type { ShaderSource } from "./types";

/** One shader past Slang, as the steps that read its reflection and WGSL share it. */
export interface Compilation {
  s: ShaderSource;
  pass: Pass | null;
  at: Locator;
  /** What the steps find wrong; the build fails with all of them at once. */
  problems: Problem[];
  reflection: Reflection;
  /** The shader's own WGSL. */
  wgsl: string;
  emitted: WgslReflection;
  /** Of the layout probe's WGSL, which declares every buffer and storage texture with its full type. */
  declared: WgslReflection;
}
