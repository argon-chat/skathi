// `sk publish`'s symbols/ folder: what a crash or error reporter needs to read the shipped script's stack frames,
// kept out of everything that ships. Any backend reads manifest.json; nothing here is vendor-specific.

import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { debugIdOf } from "../debug-id";

export const SYMBOLS_SCHEMA = "skathi.symbols";

/** What a build writes into the folder; the folder itself may hold the user's own files. */
export const SYMBOL_FILES = ["app.prod.js", "app.prod.js.map", "app.image.symbols", "manifest.json"] as const;

/** The URL the host evaluates the bundle under, as it appears in stack frames. */
export const SCRIPT_URL = "sk://app.prod.js";

export interface SymbolsManifest {
  schema: typeof SYMBOLS_SCHEMA;
  version: 1;
  /** `build` is what the host reports as the app's build: the hash of the payload index. */
  app: { name: string; version: string; build: string };
  host: { skathi: string; variant: string };
  platform: string;
  arch: string;
  engine: "jit" | "aot";
  files: { path: string; url: string; debugId: string; sha256: string; sourceMap: string | null }[];
  /** The app's native image: what `sk-aot symbols` wrote of it, and where it is in the module that carries it. */
  image?: { path: string; module: string; address: number; lineOffset: number };
}

/** The native image of the app for {@link writeSymbols}; `symbols` is what `sk-aot symbols` wrote. */
export interface ImageSymbols {
  symbols: string;
  module: string;
  address: number;
  lineOffset: number;
}

/**
 * Writes `dir`/app.prod.js (the shipped bytes), and manifest.json; `dir`/app.prod.js.map is prod.ts's own output.
 * Returns the manifest's path.
 */
export function writeSymbols(
  dir: string,
  script: Uint8Array,
  about: Omit<SymbolsManifest, "schema" | "version" | "files" | "image">,
  image: ImageSymbols | null = null,
): string {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "app.prod.js"), script);
  const manifest: SymbolsManifest = {
    schema: SYMBOLS_SCHEMA,
    version: 1,
    ...about,
    files: [
      {
        path: "app.prod.js",
        url: SCRIPT_URL,
        debugId: debugIdOf(script),
        sha256: createHash("sha256").update(script).digest("hex"),
        sourceMap: existsSync(join(dir, "app.prod.js.map")) ? "app.prod.js.map" : null,
      },
    ],
  };
  if (image) {
    const { symbols, ...place } = image;
    copyFileSync(symbols, join(dir, "app.image.symbols"));
    manifest.image = { path: "app.image.symbols", ...place };
  }
  const path = join(dir, "manifest.json");
  writeFileSync(path, JSON.stringify(manifest, null, 2) + "\n");
  return path;
}
