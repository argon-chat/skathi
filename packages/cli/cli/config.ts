// `sk.config.json`, as `sk build` reads it. Keys beyond the dev builder's (name, window, devtools):
//
//   "name"                       identity: %LOCALAPPDATA%\<name>\storage, the devtools slot
//   "productName", "version"     display name (default window.title ?? name); default: package.json version
//   "httpCache": { "maxMB": 256 }  disk HTTP cache cap; 0 or false = none
//   "colorPicker": "system"      <input type=color> opens the OS dialog instead of the in-window picker
//   "input": { "wheelScrollScale": 2 }  a wheel notch scrolls the app twice as far (WheelEvent unchanged)
//   "effects": { "prewarm": true }  the app's --shading pipelines are built before the frame that first draws them
//                                (a list of names builds only those; default false: built in that frame)
//   "id", "singleInstance", "raiseOnSecondInstance", "protocols"  launch identity and URL schemes
//   "assets", "publicDir"        what is packaged (relative to the app root); Vite's public/, keyed relative to it
//   "packs": [{ "name": "fonts", "match": ["**/*.woff2"] }, { "name": "assets" }]
//                                assets in their own .skpk files, in order; no "match" takes the rest
//   "define", "aliases"          Vite's `define`; a bare module name -> the app's own stand-in file
//   "edition": "iot"             the host the app is built for (default "desktop"; "mobile" is not buildable yet)
//   "publishDevtools": true      sk publish keeps devtools (the standard host instead of no-devtools)
//   "aot": true                  sk build and sk publish compile the app to a native image (Windows x64)
//   "publishJit": false          an AOT sk publish for Windows uses a host without the JIT or WebAssembly
//   "publishSingleFile": true    sk publish writes one exe: the native images, the ICU data and the packs go inside it
//   "trim": true                 sk publish cuts the features the app does not use out of the exe (Windows x64)
//   "keep": ["webgpu"], "remove": ["lottie"]  what "trim" leaves in or takes out whatever the code shows
//   "intl": "invariant"          ship no ICU locale data beside the app (default "full": icu.skpk)
//   "memory": "low"              the engine's allocator keeps no memory in reserve (default "default")
//   "textRendering": "optimized" the platform's text rasterizer (default "skathi-mode" on Windows and Linux)
//   "gpu": "high-performance"    the GPU to draw with on a machine with two (default: the system's choice)
//   "permissions": { "ffi": [{ "name": "sqlite3", "path": "$APP/lib/sqlite3" }] }
//                                the libraries skathi:ffi may load; none without it
//   "permissions": { "process": [{ "name": "git", "path": "$PATH/git", "args": ["status"] }] }
//                                the programs skathi:process may start, and their arguments
//   "permissions": { "fs": { "read": ["$DOCUMENTS"], "write": [{ "linux": "/sys/class/backlight" }] } }
//                                what skathi:fs may reach besides the app's own folders; write includes read
//   "permissions": { "serial": ["/dev/serial/by-id/usb-FTDI_*", { "windows": "COM3" }, { "usb": { "vendorId": "0403" } }] }
//                                the serial ports skathi:serial may open; "*" for any
//   "permissions": { "hid": [{ "vendorId": "1209", "productId": "0001", "usagePage": "ff00" }] }
//                                the USB HID devices skathi:hid may open, and with a usage page only those collections
//   "permissions": { "usb": [{ "vendorId": "1209", "productId": "0001", "interfaces": [3] }] }
//                                the USB devices skathi:usb may open; "protectedInterfaces" for the protected classes
//   "permissions": { "network": { "tcp": ["192.168.1.50:502", "*.plant.local:1883"] } }
//                                where TcpSocket of skathi:network may connect
//   "windows": { exeName, icon, company, copyright, description, console, shaderModel, sign }
//                                shaderModel: "6.0"…"6.9", forced for WebGPU without a dxcompiler.dll beside the exe
//   "macos": { bundleId, exeName, icon, category, minimumSystemVersion, copyright,
//              microphoneUsageDescription, cameraUsageDescription, sign }
//
// Unknown keys under `windows` and `macos` are ERRORS (a typo'd "icno" must not ship an iconless
// exe silently); unknown top-level keys are warnings, since the file is shared with other tools.

import { existsSync, readFileSync, statSync } from "node:fs";
import { basename, dirname, isAbsolute, join, resolve, sep } from "node:path";
import { parseRule } from "../network-rules";
import { currentPlatform, type Platform } from "./platform";
import { numericVersion } from "./versioninfo";

/** A prod host's name, the key the host cache and the release find it by: the whole engine, with or without devtools, or without the JIT. */
export type Variant = string;
export const NO_JIT_VARIANT: Variant = "aot-nojit";
export const NO_JIT_DEVTOOLS_VARIANT: Variant = "aot-nojit-devtools";
export const VARIANTS: readonly Variant[] = ["standard", "no-devtools", NO_JIT_VARIANT, NO_JIT_DEVTOOLS_VARIANT];

export const noJitVariant = (variant: Variant): boolean =>
  variant === NO_JIT_VARIANT || variant === NO_JIT_DEVTOOLS_VARIANT;

export const variantList = (variants: readonly Variant[]): string =>
  `${variants.slice(0, -1).join(", ")} or ${variants.at(-1)}`;

/** The prod variants a release has for `platform`. */
export const platformVariants = (platform: Platform, arch: string = process.arch): Variant[] =>
  VARIANTS.filter((v) => !noJitVariant(v) || platform === "windows" || (platform === "macos" && arch === "arm64"));

/** The cargo features of sk-app every published desktop host carries (crates/sk-app/src/payload.rs `OPTIONAL`, after devtools). */
export const ENGINE_FEATURES = ["audio", "clipboard", "storages", "indexeddb", "webgpu"] as const;

/** The set of APIs a host gives the app; a host reports its own in `--sk-host-info`. */
export type Edition = "desktop" | "iot" | "mobile";
export const EDITIONS: readonly Edition[] = ["desktop", "iot", "mobile"];
export const DESKTOP: Edition = "desktop";
export const isEdition = (value: unknown): value is Edition => EDITIONS.some((e) => e === value);

/** `sk build` and `sk dev` refuse an edition that has no host yet. */
export function requireBuildableEdition(edition: Edition): void {
  if (edition === "mobile") {
    throw new ConfigError(
      'sk.config.json "edition": "mobile" is not supported yet; build with "desktop" or "iot" for now',
    );
  }
}

export const PARTS_NOT_SELECTABLE =
  "engine parts are no longer selectable: every published app carries the whole engine. " +
  '"publishDevtools": true in sk.config.json keeps devtools in sk publish builds; ' +
  "to trim the engine, embed it with the sk-app crate (sk_app::embed) and its cargo features";

export function parseVariant(v: unknown, where: string): Variant {
  const name = typeof v === "string" ? v.trim() : "";
  if (VARIANTS.includes(name)) return name;
  throw new ConfigError(`${where}: ${JSON.stringify(v)} is not a workload variant — ${variantList(VARIANTS)}`);
}

const CARGO_FEATURES: Record<Variant, string> = {
  standard: "prod,icu-root",
  "no-devtools": "prod,no-devtools,icu-root",
  [NO_JIT_VARIANT]: "prod,no-devtools,icu-root,native-aot,no-jit,no-wasm",
  [NO_JIT_DEVTOOLS_VARIANT]: "prod,icu-root,native-aot,no-jit,no-wasm",
};

/** A published host links only the root ICU locale; `sk build` ships the rest beside the app (`"intl"`). */
export function cargoFeatureArgs(variant: Variant, edition: Edition = DESKTOP): string[] {
  const features = CARGO_FEATURES[parseVariant(variant, "cargo")]!;
  // The desktop host has the debugger by default, and only the standard variant can use it.
  if (edition === DESKTOP && variant !== "standard") return ["--no-default-features", "--features", `full,${features}`];
  return ["--features", features];
}

export interface WindowsConfig {
  exeName?: string | undefined;
  icon?: string | undefined;
  company?: string | undefined;
  copyright?: string | undefined;
  description?: string | undefined;
  console?: boolean;
  shaderModel?: ShaderModel;
  sign?: WindowsSigningConfig;
}

export type WindowsSigningConfig = { timestampUrl?: string } & (
  | { provider: "azure-key-vault"; credentials?: "direct" | "powershell" }
  | { provider: "pfx"; file: string; passwordEnv?: string }
  | { provider: "windows-store"; thumbprint: string; storeLocation?: "CurrentUser" | "LocalMachine" }
);

export const DEFAULT_PFX_PASSWORD_ENV = "SK_SIGN_PFX_PASSWORD";

export function signingPasswordEnv(value: unknown): string {
  if (typeof value !== "string" || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(value))
    throw new ConfigError(
      "The PFX password environment variable name must use letters, digits or underscores and start with a letter or underscore.",
    );
  return value;
}

export function signingThumbprint(value: unknown): string {
  // Windows' certificate viewer can include a left-to-right mark when copying the thumbprint.
  const hex = typeof value === "string" ? value.replace(/[\s:\u200e]/g, "").toUpperCase() : "";
  if (!/^[A-F0-9]{40}$/.test(hex))
    throw new ConfigError("The Windows certificate thumbprint must be a SHA-1 fingerprint of 40 hexadecimal digits.");
  return hex;
}

export function signingStoreLocation(value: unknown): "CurrentUser" | "LocalMachine" {
  if (value !== "CurrentUser" && value !== "LocalMachine")
    throw new ConfigError('The Windows certificate store location must be "CurrentUser" or "LocalMachine".');
  return value;
}

export function timestampEndpoint(value: unknown): string {
  const url = typeof value === "string" ? URL.parse(value) : null;
  if (!url || !["http:", "https:"].includes(url.protocol) || url.username || url.password || url.hash)
    throw new ConfigError("The signing timestamp URL must be an HTTP or HTTPS endpoint without embedded credentials.");
  return url.href;
}

function parseWindowsSigning(value: unknown, appRoot: string): WindowsSigningConfig {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new ConfigError('sk.config.json "windows.sign" must be an object with a signing provider.');
  const settings = value as Record<string, unknown>;
  const provider = settings.provider;
  if (provider !== "azure-key-vault" && provider !== "pfx" && provider !== "windows-store")
    throw new ConfigError(
      'sk.config.json "windows.sign.provider" must be "azure-key-vault", "pfx" or "windows-store".',
    );
  const providerKeys = {
    "azure-key-vault": ["credentials"],
    pfx: ["file", "passwordEnv"],
    "windows-store": ["thumbprint", "storeLocation"],
  };
  const known = ["provider", "timestampUrl", ...providerKeys[provider]];
  if (Object.keys(settings).some((key) => !key.startsWith("$") && !known.includes(key)))
    throw new ConfigError(`sk.config.json "windows.sign" with provider "${provider}" accepts ${known.join(", ")}.`);

  let config: WindowsSigningConfig;
  if (provider === "pfx") {
    if (typeof settings.file !== "string" || !settings.file.trim())
      throw new ConfigError('sk.config.json "windows.sign.file" must be the path to the PFX file.');
    config = { provider, file: resolve(appRoot, settings.file.trim()) };
    if (settings.passwordEnv !== undefined) config.passwordEnv = signingPasswordEnv(settings.passwordEnv);
  } else if (provider === "windows-store") {
    config = { provider, thumbprint: signingThumbprint(settings.thumbprint) };
    if (settings.storeLocation !== undefined) config.storeLocation = signingStoreLocation(settings.storeLocation);
  } else {
    config = { provider };
    if (settings.credentials !== undefined) {
      if (settings.credentials !== "direct" && settings.credentials !== "powershell")
        throw new ConfigError('sk.config.json "windows.sign.credentials" must be "direct" or "powershell".');
      config.credentials = settings.credentials;
    }
  }
  if (settings.timestampUrl !== undefined) config.timestampUrl = timestampEndpoint(settings.timestampUrl);
  return config;
}

/** `"macos"`, defaults applied. Read on every platform, so a typo fails a Windows build too. */
export interface MacConfig {
  bundleId: string;
  bundleIdFrom: "macos.bundleId" | "id";
  exeName: string;
  iconPath: string | null;
  category: string | null;
  minimumSystemVersion: string;
  copyright: string | null;
  microphoneUsageDescription: string | null;
  cameraUsageDescription: string | null;
  /** A codesign identity; `"-"` signs ad hoc; `false` leaves the bundle unsigned. `undefined`: ad hoc wherever `codesign` exists. */
  sign: string | false | undefined;
  /** Merged over the derived entitlements when signing with an identity. */
  entitlements: Record<string, boolean | string | string[]>;
}

export const MACOS_MINIMUM = "13.0";

export interface AppConfig {
  appRoot: string;
  entry: string;
  configPath: string | null;
  raw: Record<string, unknown>;
  name: string;
  productName: string;
  version: string;
  versionFrom: "sk.config.json" | "package.json" | "default";
  assets: string[];
  assetsDeclared: boolean;
  publicDir: string | null;
  packs: PackConfig[];
  /** The host edition the app is built for. */
  edition: Edition;
  /** Whether `sk build` and `sk publish` compile the app to a native image (`--aot` / `--no-aot` win). */
  aot: boolean;
  /** Whether `sk publish` includes devtools. */
  publishDevtools: boolean;
  /** False: `sk publish` uses a Windows AOT workload without the JIT or WebAssembly. */
  publishJit: boolean;
  /** True: `sk publish` puts what it would write beside the exe (native images, ICU data, packs) inside it. */
  publishSingleFile: boolean;
  /** True: `sk publish` cuts the features the app does not use out of the executable. */
  trim: boolean;
  /** Features `trim` leaves in, or takes out, whatever the app's code shows. */
  keep: string[];
  remove: string[];
  /** `full`: every ICU locale, shipped as icu.skpk beside the app; `invariant`: the root locale only. */
  intl: IntlMode;
  /** `low`: the engine's allocator commits pages as they fill and returns freed memory at once. */
  memory: MemoryMode;
  /** Which rasterizer draws text; `undefined`: the platform's default. */
  textRendering: TextRenderingMode | undefined;
  /** Which GPU the host draws with; `undefined`: the system's choice. */
  gpu: GpuPreference | undefined;
  /** What the app may reach outside the web platform; `undefined` when sk.config.json asks for nothing. */
  permissions: Permissions | undefined;
  windows: WindowsConfig;
  macos: MacConfig;
  exeName: string;
  iconPath: string | null;
  id: string;
  launch: LaunchConfig;
  /** The OSes `sk publish` packages for; null: this OS only. */
  platforms: Platform[] | null;
  warnings: string[];
}

/** One asset pack: `<name>.skpk` beside the payload, holding the assets whose key matches `match` (none: every asset no earlier pack took). */
export interface PackConfig {
  name: string;
  match: string[] | null;
}

export type IntlMode = "full" | "invariant";
export const INTL_MODES: readonly IntlMode[] = ["full", "invariant"];
export type MemoryMode = "default" | "low";
export const MEMORY_MODES: readonly MemoryMode[] = ["default", "low"];
export type TextRenderingMode = "skathi-mode" | "optimized";
export const TEXT_RENDERING_MODES: readonly TextRenderingMode[] = ["skathi-mode", "optimized"];
export type GpuPreference = "default" | "low-power" | "high-performance";
export const GPU_PREFERENCES: readonly GpuPreference[] = ["default", "low-power", "high-performance"];

const PACK_NAME = /^[a-z0-9][a-z0-9_-]{0,63}$/;
/** Pack file names the build writes itself. */
const RESERVED_PACKS = new Set(["app", "icu"]);
export const PACK_KEYS: ReadonlySet<string> = new Set(["name", "match"]);

function parsePacks(raw: unknown): PackConfig[] {
  if (raw === undefined) return [];
  const bad = (why: string) => new ConfigError(`sk.config.json "packs": ${why}`);
  if (!Array.isArray(raw)) throw bad('must be an array of { "name": …, "match"?: [globs] }');
  const seen = new Set<string>();
  return raw.map((p, i) => {
    if (!p || typeof p !== "object" || Array.isArray(p)) throw bad(`entry ${i} must be an object`);
    const { name, match } = p as Record<string, unknown>;
    const extra = Object.keys(p).filter((k) => !k.startsWith("$") && !PACK_KEYS.has(k));
    if (extra.length)
      throw bad(
        `entry ${i} has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")} — known keys are ${[...PACK_KEYS].join(", ")}`,
      );
    if (typeof name !== "string" || !PACK_NAME.test(name) || RESERVED_PACKS.has(name)) {
      throw bad(
        `entry ${i}: "name" must be lowercase letters, digits, "-" or "_" (and not "app" or "icu") — it names the file <name>.skpk`,
      );
    }
    if (seen.has(name)) throw bad(`two packs are named ${JSON.stringify(name)}`);
    seen.add(name);
    if (
      match !== undefined &&
      (!Array.isArray(match) || !match.length || match.some((m) => typeof m !== "string" || !m.trim()))
    ) {
      throw bad(
        `${JSON.stringify(name)}: "match" must be a non-empty array of globs over asset keys, or left out to take the rest`,
      );
    }
    return { name, match: match === undefined ? null : (match as string[]).map((m) => m.trim()) };
  });
}

export interface LaunchConfig {
  id: string;
  singleInstance: boolean;
  raiseOnSecondInstance: boolean;
  protocols: string[];
}

export const TOP_LEVEL: ReadonlySet<string> = new Set([
  "name",
  "platforms",
  "productName",
  "version",
  "window",
  "devtools",
  "publishDevtools",
  "publishJit",
  "publishSingleFile",
  "trim",
  "keep",
  "remove",
  "aot",
  "edition",
  "svelte",
  "intl",
  "memory",
  "textRendering",
  "gpu",
  "permissions",
  "httpCache",
  "colorPicker",
  "input",
  "effects",
  "assets",
  "publicDir",
  "packs",
  "define",
  "aliases",
  "check",
  "windows",
  "macos",
  "id",
  "singleInstance",
  "raiseOnSecondInstance",
  "protocols",
  "package",
  "sentry",
]);

export const SCHEME = /^[a-z][a-z0-9+.-]{0,62}$/;
/** Schemes an app may never claim; the host refuses them too, this makes it a build error. */
export const RESERVED_SCHEMES: ReadonlySet<string> = new Set([
  "http",
  "https",
  "file",
  "ftp",
  "mailto",
  "tel",
  "data",
  "blob",
  "javascript",
  "about",
  "vbscript",
  "search-ms",
]);
/** An id names a kernel object and a registry value: keep it to a safe alphabet. */
const ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

function readLaunch(raw: Record<string, unknown>, name: string): LaunchConfig {
  const bool = (k: string, dflt: boolean): boolean => {
    const v = raw[k];
    if (v === undefined) return dflt;
    if (typeof v !== "boolean") throw new ConfigError(`sk.config.json "${k}" must be true or false`);
    return v;
  };
  let id = name;
  if (raw.id !== undefined) {
    if (typeof raw.id !== "string" || !ID.test(raw.id.trim())) {
      throw new ConfigError(
        'sk.config.json "id" must be a reverse-DNS style identifier (letters, digits, ".", "_", "-"), e.g. "gl.argon.notes"',
      );
    }
    id = raw.id.trim();
  }
  const protocols: string[] = [];
  if (raw.protocols !== undefined) {
    if (!Array.isArray(raw.protocols))
      throw new ConfigError('sk.config.json "protocols" must be an array of scheme names');
    for (const p of raw.protocols) {
      const s = typeof p === "string" ? p.trim().toLowerCase().replace(/:\/*$/, "") : "";
      if (!SCHEME.test(s)) {
        throw new ConfigError(
          `sk.config.json "protocols": ${JSON.stringify(p)} is not a URL scheme (a letter, then letters, digits, "+", "-" or ".")`,
        );
      }
      if (RESERVED_SCHEMES.has(s) || s.startsWith("ms-")) {
        throw new ConfigError(
          `sk.config.json "protocols": "${s}" belongs to the browser or to Windows and cannot be registered by an app`,
        );
      }
      if (!protocols.includes(s)) protocols.push(s);
    }
  }
  return {
    id,
    singleInstance: bool("singleInstance", false),
    raiseOnSecondInstance: bool("raiseOnSecondInstance", true),
    protocols,
  };
}
export const WINDOWS_KEYS: ReadonlySet<string> = new Set([
  "exeName",
  "icon",
  "company",
  "copyright",
  "description",
  "console",
  "shaderModel",
  "sign",
]);
/** wgpu's `DxcShaderModel`s, which the host may force without a DXC (redjs `backend::SHADER_MODELS`). */
export const SHADER_MODELS = ["6.0", "6.1", "6.2", "6.3", "6.4", "6.5", "6.6", "6.7", "6.8", "6.9"] as const;
export type ShaderModel = (typeof SHADER_MODELS)[number];
const REMOVED_WINDOWS_KEYS = new Set(["host", "features", "without"]);
export const MACOS_KEYS: ReadonlySet<string> = new Set([
  "bundleId",
  "exeName",
  "icon",
  "category",
  "minimumSystemVersion",
  "copyright",
  "microphoneUsageDescription",
  "cameraUsageDescription",
  "sign",
  "entitlements",
]);
export const BUNDLE_ID = /^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/;
const CATEGORY = /^public\.app-category\.[a-z]+(-[a-z]+)*$/;

function readMacos(
  raw: unknown,
  appRoot: string,
  fallback: { id: string; productName: string; name: string; icon: string | null; copyright?: string | undefined },
  warnings: string[],
): MacConfig {
  if (raw !== undefined && (!raw || typeof raw !== "object" || Array.isArray(raw))) {
    throw new ConfigError('sk.config.json "macos" must be an object');
  }
  const m = (raw ?? {}) as Record<string, unknown>;
  for (const key of Object.keys(m)) {
    if (key.startsWith("$")) continue;
    if (!MACOS_KEYS.has(key)) {
      throw new ConfigError(
        `sk.config.json "macos": unknown key ${JSON.stringify(key)} — known keys are ${[...MACOS_KEYS].join(", ")}`,
      );
    }
  }
  const where = (k: string) => `sk.config.json macos.${k}`;

  const explicitId = str(m.bundleId, where("bundleId"));
  if (explicitId !== undefined && !BUNDLE_ID.test(explicitId)) {
    throw new ConfigError(
      `sk.config.json "macos.bundleId": ${JSON.stringify(explicitId)} is not a bundle identifier — reverse-DNS, ` +
        'letters, digits, "-" and "." only, e.g. "gl.argon.notes"',
    );
  }
  // "id" allows "_", which a bundle identifier does not.
  const bundleId = explicitId ?? fallback.id.replace(/_/g, "-");

  let category: string | null = null;
  const cat = str(m.category, where("category"));
  if (cat !== undefined) {
    category = cat.startsWith("public.app-category.") ? cat : `public.app-category.${cat}`;
    if (!CATEGORY.test(category)) {
      throw new ConfigError(
        `sk.config.json "macos.category": ${JSON.stringify(cat)} is not an app category — e.g. "developer-tools" ` +
          'or "public.app-category.social-networking" (Apple\'s LSApplicationCategoryType list)',
      );
    }
  }

  const min = str(m.minimumSystemVersion, where("minimumSystemVersion")) ?? MACOS_MINIMUM;
  if (!/^\d+(\.\d+){0,2}$/.test(min)) {
    throw new ConfigError(
      `sk.config.json "macos.minimumSystemVersion": ${JSON.stringify(min)} is not a version like "13.0"`,
    );
  }
  const [maj = 0, minor = 0] = min.split(".").map(Number);
  const [wantMaj = 0, wantMinor = 0] = MACOS_MINIMUM.split(".").map(Number);
  if (maj < wantMaj || (maj === wantMaj && minor < wantMinor)) {
    warnings.push(
      `sk.config.json "macos.minimumSystemVersion" ${min} is below ${MACOS_MINIMUM}, which the workload is built for — ` +
        "an older macOS will offer to open the app and then fail to load it",
    );
  }

  let sign: MacConfig["sign"];
  if (m.sign !== undefined) {
    if (m.sign === false) sign = false;
    else if (typeof m.sign === "string" && m.sign.trim()) sign = m.sign.trim();
    else {
      throw new ConfigError(
        'sk.config.json "macos.sign" must be a codesign identity, "-" (ad hoc) or false (leave unsigned)',
      );
    }
  }

  const entitlements: MacConfig["entitlements"] = {};
  if (m.entitlements !== undefined) {
    const shape =
      'sk.config.json "macos.entitlements" must map entitlement keys to true/false, a string or a list of strings, ' +
      'e.g. { "com.apple.security.network.client": true }';
    if (!m.entitlements || typeof m.entitlements !== "object" || Array.isArray(m.entitlements)) {
      throw new ConfigError(shape);
    }
    for (const [key, value] of Object.entries(m.entitlements)) {
      const list = Array.isArray(value) && value.every((v) => typeof v === "string");
      if (
        !/^[A-Za-z0-9][A-Za-z0-9.-]*$/.test(key) ||
        !(typeof value === "boolean" || typeof value === "string" || list)
      ) {
        throw new ConfigError(`${shape} — ${JSON.stringify(key)} is not one`);
      }
      entitlements[key] = value as boolean | string | string[];
    }
  }

  let iconPath = fallback.icon;
  const icon = str(m.icon, where("icon"));
  if (icon) {
    iconPath = isAbsolute(icon) ? icon : join(appRoot, icon);
    if (!existsSync(iconPath)) throw new ConfigError(`sk.config.json "macos.icon": ${iconPath} does not exist`);
  }

  const exeName =
    sanitizeExeName(str(m.exeName, where("exeName")) ?? fallback.productName) ||
    sanitizeExeName(fallback.name) ||
    "app";
  return {
    bundleId,
    bundleIdFrom: explicitId ? "macos.bundleId" : "id",
    exeName,
    iconPath,
    category,
    minimumSystemVersion: min,
    copyright: str(m.copyright, where("copyright")) ?? fallback.copyright ?? null,
    microphoneUsageDescription: str(m.microphoneUsageDescription, where("microphoneUsageDescription")) ?? null,
    cameraUsageDescription: str(m.cameraUsageDescription, where("cameraUsageDescription")) ?? null,
    sign,
    entitlements,
  };
}
const ENTRY_CANDIDATES = ["src/main.ts", "src/main.js", "src/main.mts", "main.ts", "main.js"];

export class ConfigError extends Error {}

/** A library `skathi:ffi` may load: the name `dlopen()` takes and where the library is. */
export interface FfiPermission {
  name: string;
  path: string;
}

/** The rule for one argument of a program: the string itself, or a pattern the whole argument matches. */
export type ProcessArgRule = string | { pattern: string };

/** A program `skathi:process` may start: the name `Process.spawn()` takes, where it is, and its arguments. */
export interface ProcessPermission {
  name: string;
  path: string;
  /** `true`: any; a list: exactly these, one rule per position; left out: none. */
  args?: true | ProcessArgRule[];
}

/** The paths `skathi:fs` may reach beyond the app's own folders, for this platform. */
export interface FsPermission {
  read: string[];
  /** Also readable. */
  write: string[];
}

export interface Permissions {
  ffi: FfiPermission[];
  /** Whether code may make a `NativePointer` from a bare address. */
  ffiAddress: boolean;
  process: ProcessPermission[];
  fs: FsPermission;
  /** The serial ports skathi:serial may open: paths, names, `"*"`, or USB devices. */
  serial: SerialRule[];
  /** The USB HID devices skathi:hid may open. */
  hid: HidRule[];
  /** The USB devices skathi:usb may open. */
  usb: UsbRule[];
  /** Where the sockets of skathi:network may connect. */
  network: NetworkPermission;
  /** Granted without asking in a host built without dialogs; the rest are denied there. */
  media: MediaPermission[];
}

/** "host:port" rules by kind of socket. */
export interface NetworkPermission {
  tcp: string[];
}

export const MEDIA_PERMISSIONS = ["microphone", "camera"] as const;
export type MediaPermission = (typeof MEDIA_PERMISSIONS)[number];

function readMedia(raw: unknown): MediaPermission[] {
  if (raw === undefined) return [];
  const known: readonly string[] = MEDIA_PERMISSIONS;
  if (!Array.isArray(raw) || !raw.every((m): m is MediaPermission => typeof m === "string" && known.includes(m))) {
    throw new ConfigError(
      `sk.config.json "permissions.media" must be a list of ${MEDIA_PERMISSIONS.map((m) => JSON.stringify(m)).join(", ")}`,
    );
  }
  return raw;
}

/** The interface classes a "permissions.usb" rule must name before the app claims one. */
export const USB_PROTECTED_CLASSES: readonly string[] = [
  "audio",
  "cdc",
  "dfu",
  "hid",
  "mass-storage",
  "printer",
  "smart-card",
  "video",
  "wireless",
];

/** A USB device skathi:usb may open: the interfaces it may claim, and the protected classes among them. Ids are four hex digits. */
export interface UsbRule {
  vendorId: string;
  productId?: string;
  serialNumber?: string;
  interfaces?: number[];
  protectedInterfaces?: string[];
}

/** A USB HID interface skathi:hid may open; with `usagePage`, and `usage`, only those collections. Ids are four hex digits. */
export interface HidRule {
  vendorId: string;
  productId?: string;
  serialNumber?: string;
  interface?: number;
  usagePage?: string;
  usage?: string;
}

/** A USB device whose serial ports skathi:serial may open, wherever it is plugged in. Ids are four hex digits. */
export interface SerialUsbRule {
  vendorId: string;
  productId?: string;
  serialNumber?: string;
  /** The USB interface of a device with several ports. */
  interface?: number;
}

export type SerialRule = string | { usb: SerialUsbRule };

export const PERMISSION_KEYS: ReadonlySet<string> = new Set([
  "ffi",
  "ffiAddress",
  "process",
  "fs",
  "serial",
  "hid",
  "usb",
  "network",
  "media",
]);
export const NETWORK_PERMISSION_KEYS: ReadonlySet<string> = new Set(["tcp"]);
export const USB_RULE_KEYS: ReadonlySet<string> = new Set([
  "vendorId",
  "productId",
  "serialNumber",
  "interfaces",
  "protectedInterfaces",
]);
export const FFI_PERMISSION_KEYS: ReadonlySet<string> = new Set(["name", "path"]);
export const PROCESS_PERMISSION_KEYS: ReadonlySet<string> = new Set(["name", "path", "args"]);
export const FS_PERMISSION_KEYS: ReadonlySet<string> = new Set(["read", "write"]);
export const SERIAL_USB_KEYS: ReadonlySet<string> = new Set(["vendorId", "productId", "serialNumber", "interface"]);
export const HID_RULE_KEYS: ReadonlySet<string> = new Set([
  "vendorId",
  "productId",
  "serialNumber",
  "interface",
  "usagePage",
  "usage",
]);
const FFI_PLATFORMS: ReadonlySet<string> = new Set(["windows", "macos", "linux"]);
/** What a "permissions.fs" path may start with besides an absolute path. */
export const FS_PREFIXES: readonly string[] = ["$HOME", "$DOCUMENTS", "$DOWNLOADS", "$DESKTOP"];

/** A "permissions.fs" path, checked for `os` (`null`: a path for every platform). */
function fsPath(value: string, where: string, os: Platform | null): string {
  const windowsPath = /^[A-Za-z]:[\\/]/.test(value) || /^[\\/]{2}[^\\/?.][^\\/]*[\\/][^\\/]+/.test(value);
  const posixPath = value.startsWith("/") && !value.startsWith("//");
  const prefix = FS_PREFIXES.find((p) => value === p || value.startsWith(`${p}/`) || value.startsWith(`${p}\\`));
  const absolute = os === "windows" ? windowsPath : os === null ? windowsPath || posixPath : posixPath;
  if (!(prefix || absolute) || /(^|[\\/])\.\.([\\/]|$)/.test(value)) {
    throw new ConfigError(
      `${where} must be an absolute path or start with ${FS_PREFIXES.join(", ")} ("$DOCUMENTS/Reports"), without "..", not ${JSON.stringify(value)}`,
    );
  }
  return value;
}

function readFsList(raw: unknown, key: string, platform: Platform): string[] {
  const where = `sk.config.json "permissions.fs.${key}"`;
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) throw new ConfigError(`${where} must be an array of paths`);
  const out: string[] = [];
  for (const [i, entry] of raw.entries()) {
    if (typeof entry === "string") {
      out.push(fsPath(entry, `${where}[${i}]`, null));
      continue;
    }
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(`${where}[${i}] must be a path, or an object of paths by platform`);
    }
    for (const [os, value] of Object.entries(entry as Record<string, unknown>)) {
      if (!FFI_PLATFORMS.has(os)) {
        throw new ConfigError(`${where}[${i}] has unknown platform ${JSON.stringify(os)} — windows, macos or linux`);
      }
      if (typeof value !== "string") throw new ConfigError(`${where}[${i}].${os} must be a string`);
      fsPath(value, `${where}[${i}].${os}`, os as Platform);
      if (os === platform) out.push(value);
    }
  }
  return out;
}

function readFs(raw: unknown, platform: Platform): FsPermission {
  if (raw === undefined) return { read: [], write: [] };
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new ConfigError('sk.config.json "permissions.fs" must be { "read": [...], "write": [...] }');
  }
  const extra = Object.keys(raw).filter((key) => !FS_PERMISSION_KEYS.has(key) && !key.startsWith("$"));
  if (extra.length) {
    throw new ConfigError(
      `sk.config.json "permissions.fs" has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")} — known keys are read, write`,
    );
  }
  const fs = raw as Record<string, unknown>;
  return { read: readFsList(fs.read, "read", platform), write: readFsList(fs.write, "write", platform) };
}

/** A "permissions.serial" rule, checked for `os` (`null`: a rule for every platform). */
function serialRule(value: string, where: string, os: Platform | null): string {
  const device = /^\/dev\/[^/]/.test(value) && !/\/\/|\/$|(^|\/)\.\.?(\/|$)/.test(value) && !value.includes("\0");
  const name = /^(\\\\\.\\)?[^\\/:?"<>|\x00-\x1f]{1,64}$/.test(value);
  const ok = value === "*" || (os === "windows" ? name : os === null ? device || name : device);
  if (!ok) {
    const shape =
      os === "windows"
        ? 'a port name ("COM3")'
        : os === null
          ? 'a path under /dev or a port name ("COM3")'
          : "a path under /dev";
    throw new ConfigError(
      `${where} must be ${shape}, where "*" stands for the rest of a name, or "*" for any port; not ${JSON.stringify(value)}`,
    );
  }
  return value;
}

/** The USB ids of a rule: vendorId, and optionally productId, serialNumber and interface. */
function readUsbIds(usb: Record<string, unknown>, where: string, keys: ReadonlySet<string>): SerialUsbRule {
  const extra = Object.keys(usb).filter((key) => !keys.has(key));
  if (extra.length) {
    throw new ConfigError(
      `${where} has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")} — known keys are ${[...keys].join(", ")}`,
    );
  }
  const rule: SerialUsbRule = { vendorId: hexId(usb, "vendorId", where) };
  if (usb.productId !== undefined) rule.productId = hexId(usb, "productId", where);
  if (usb.serialNumber !== undefined) {
    if (typeof usb.serialNumber !== "string" || usb.serialNumber === "") {
      throw new ConfigError(`${where}.serialNumber must be a non-empty string`);
    }
    rule.serialNumber = usb.serialNumber;
  }
  if (usb.interface !== undefined) {
    const n = usb.interface;
    if (typeof n !== "number" || !Number.isInteger(n) || n < 0 || n > 255) {
      throw new ConfigError(`${where}.interface must be a whole number from 0 to 255`);
    }
    rule.interface = n;
  }
  return rule;
}

function hexId(o: Record<string, unknown>, key: string, where: string): string {
  const value = o[key];
  if (typeof value !== "string" || !/^[0-9a-fA-F]{4}$/.test(value)) {
    throw new ConfigError(
      `${where}.${key} must be four hex digits in a string, as lsusb and Device Manager print it ("0403"), not ${JSON.stringify(value)}`,
    );
  }
  return value.toLowerCase();
}

function readSerialUsb(raw: unknown, where: string): SerialUsbRule {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new ConfigError(
      `${where} must be { "vendorId": "0403", "productId"?: "6001", "serialNumber"?: …, "interface"?: 0 }`,
    );
  }
  return readUsbIds(raw as Record<string, unknown>, where, SERIAL_USB_KEYS);
}

function readHid(raw: unknown): HidRule[] {
  const where = 'sk.config.json "permissions.hid"';
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) throw new ConfigError(`${where} must be an array of { "vendorId": "1209", … }`);
  return raw.map((entry, i) => {
    const at = `${where}[${i}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(
        `${at} must be { "vendorId": "1209", "productId"?: "0001", "serialNumber"?: …, "interface"?: 2, "usagePage"?: "ff00", "usage"?: "0001" }`,
      );
    }
    const o = entry as Record<string, unknown>;
    const rule: HidRule = readUsbIds(o, at, HID_RULE_KEYS);
    if (o.usagePage !== undefined) rule.usagePage = hexId(o, "usagePage", at);
    if (o.usage !== undefined) {
      if (o.usagePage === undefined) {
        throw new ConfigError(`${at}.usage means nothing without "usagePage": add the page the usage is on ("ff00")`);
      }
      rule.usage = hexId(o, "usage", at);
    }
    return rule;
  });
}

function readUsb(raw: unknown): UsbRule[] {
  const where = 'sk.config.json "permissions.usb"';
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) throw new ConfigError(`${where} must be an array of { "vendorId": "1209", … }`);
  return raw.map((entry, i) => {
    const at = `${where}[${i}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(
        `${at} must be { "vendorId": "1209", "productId"?: "0001", "serialNumber"?: …, "interfaces"?: [3], "protectedInterfaces"?: ["smart-card"] }`,
      );
    }
    const o = entry as Record<string, unknown>;
    const rule: UsbRule = readUsbIds(o, at, USB_RULE_KEYS);
    if (o.interfaces !== undefined) {
      const list = o.interfaces;
      if (
        !Array.isArray(list) ||
        !list.every((n) => typeof n === "number" && Number.isInteger(n) && n >= 0 && n <= 255)
      ) {
        throw new ConfigError(`${at}.interfaces must be a list of whole numbers from 0 to 255`);
      }
      rule.interfaces = list as number[];
    }
    if (o.protectedInterfaces !== undefined) {
      const list = o.protectedInterfaces;
      if (!Array.isArray(list) || !list.every((c) => typeof c === "string" && USB_PROTECTED_CLASSES.includes(c))) {
        throw new ConfigError(
          `${at}.protectedInterfaces must be a list of ${USB_PROTECTED_CLASSES.map((c) => JSON.stringify(c)).join(", ")}`,
        );
      }
      rule.protectedInterfaces = list as string[];
    }
    return rule;
  });
}

function readSerial(raw: unknown, platform: Platform): SerialRule[] {
  const where = 'sk.config.json "permissions.serial"';
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) throw new ConfigError(`${where} must be an array of port paths or names`);
  const out: SerialRule[] = [];
  for (const [i, entry] of raw.entries()) {
    if (typeof entry === "string") {
      out.push(serialRule(entry, `${where}[${i}]`, null));
      continue;
    }
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(`${where}[${i}] must be a port path or name, or an object of them by platform`);
    }
    if ("usb" in entry) {
      if (Object.keys(entry).length > 1) {
        throw new ConfigError(
          `${where}[${i}]: "usb" does not go with windows, macos or linux in one rule; give each its own entry`,
        );
      }
      out.push({ usb: readSerialUsb((entry as Record<string, unknown>).usb, `${where}[${i}].usb`) });
      continue;
    }
    if (Object.keys(entry).length === 0) {
      throw new ConfigError(`${where}[${i}] is empty; give a rule for windows, macos or linux`);
    }
    for (const [os, value] of Object.entries(entry as Record<string, unknown>)) {
      if (!FFI_PLATFORMS.has(os)) {
        throw new ConfigError(`${where}[${i}] has unknown platform ${JSON.stringify(os)} — windows, macos or linux`);
      }
      if (typeof value !== "string") throw new ConfigError(`${where}[${i}].${os} must be a string`);
      serialRule(value, `${where}[${i}].${os}`, os as Platform);
      if (os === platform) out.push(value);
    }
  }
  return out;
}

function readNetwork(raw: unknown): NetworkPermission {
  const where = 'sk.config.json "permissions.network"';
  if (raw === undefined) return { tcp: [] };
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new ConfigError(`${where} must be { "tcp": ["host:port", …] }`);
  }
  const extra = Object.keys(raw).filter((key) => !NETWORK_PERMISSION_KEYS.has(key) && !key.startsWith("$"));
  if (extra.length) {
    throw new ConfigError(
      `${where} has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")} — known keys are ${[...NETWORK_PERMISSION_KEYS].join(", ")}`,
    );
  }
  const tcp = (raw as Record<string, unknown>).tcp;
  if (tcp === undefined) return { tcp: [] };
  if (!Array.isArray(tcp)) throw new ConfigError(`${where}.tcp must be an array of "host:port" rules`);
  return {
    tcp: tcp.map((rule, i) => {
      if (typeof rule !== "string" || !parseRule(rule)) {
        throw new ConfigError(
          `${where}.tcp[${i}] must be "host:port": an IP address ("192.168.1.50", "[fe80::1]"), a subnet ("10.20.0.0/16", "[fd00::/8]"), a name ("broker.example.com"), "*." and a name for every name under it, or "*"; a port, a range ("5000-5010") or "*"; not ${JSON.stringify(rule)}`,
        );
      }
      return rule;
    }),
  };
}

/** Lookaround and backreferences: JS has them, the host's matcher does not. */
const UNSUPPORTED_PATTERN = /\(\?<?[=!]|\\[1-9]|\\k</;

function processPath(value: string, where: string, os: Platform | null): string {
  const named = (prefix: string) => {
    const name = value.slice(prefix.length);
    return /^[\w-][\w.-]*$/.test(name);
  };
  const absolute =
    os === "windows"
      ? /^[A-Za-z]:[\\/]/.test(value)
      : os === null
        ? /^[A-Za-z]:[\\/]/.test(value) || value.startsWith("/")
        : value.startsWith("/");
  const inside = value.startsWith("$APP/") && ffiInside(value.slice(5));
  if (!(
    inside ||
    (value.startsWith("$SYSTEM/") && named("$SYSTEM/")) ||
    (value.startsWith("$PATH/") && named("$PATH/")) ||
    (absolute && !/^[\\/]{2}/.test(value) && !/[\\/]\.\.([\\/]|$)/.test(value))
  )) {
    throw new ConfigError(
      `${where} must be "$APP/<a path inside the app>", "$SYSTEM/<a program name>", "$PATH/<a program name>" or an absolute path, not ${JSON.stringify(value)}`,
    );
  }
  return value;
}

function ffiInside(rest: string): boolean {
  const parts = rest.split("/");
  return parts.length > 0 && parts.every((part) => part !== "" && part !== "." && part !== "..") && !/[\\:]/.test(rest);
}

function processArgs(value: unknown, where: string): true | ProcessArgRule[] | undefined {
  if (value === undefined || value === false) return undefined;
  if (value === true) return true;
  if (!Array.isArray(value)) {
    throw new ConfigError(`${where} must be true, or a list of strings and { "pattern": "<regular expression>" }`);
  }
  return value.map((rule: unknown, i) => {
    if (typeof rule === "string") return rule;
    const pattern =
      rule && typeof rule === "object" && !Array.isArray(rule) && Object.keys(rule).length === 1
        ? (rule as Record<string, unknown>).pattern
        : undefined;
    if (typeof pattern !== "string") {
      throw new ConfigError(`${where}[${i}] must be a string, or { "pattern": "<regular expression>" }`);
    }
    try {
      new RegExp(pattern, "u");
    } catch (e) {
      throw new ConfigError(
        `${where}[${i}]: ${JSON.stringify(pattern)} is not a regular expression: ${(e as Error).message}`,
      );
    }
    if (UNSUPPORTED_PATTERN.test(pattern)) {
      throw new ConfigError(
        `${where}[${i}]: lookaround and backreferences are not supported in ${JSON.stringify(pattern)}`,
      );
    }
    return { pattern };
  });
}

function readProcess(raw: unknown, platform: Platform): ProcessPermission[] {
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) {
    throw new ConfigError('sk.config.json "permissions.process" must be an array of { "name", "path", "args" }');
  }
  const out: ProcessPermission[] = [];
  const names = new Set<string>();
  for (const [i, entry] of raw.entries()) {
    const where = `sk.config.json "permissions.process": entry ${i}`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(`${where} must be { "name", "path", "args" }`);
    }
    const e = entry as Record<string, unknown>;
    const extra = Object.keys(e).filter((key) => !PROCESS_PERMISSION_KEYS.has(key));
    if (extra.length) {
      throw new ConfigError(`${where} has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")}`);
    }
    if (typeof e.name !== "string" || !/^[\w-][\w.-]*$/.test(e.name)) {
      throw new ConfigError(
        `${where}: "name" must be letters, digits, ".", "_" or "-": it is what Process.spawn() takes`,
      );
    }
    if (names.has(e.name)) throw new ConfigError(`${where}: the name ${JSON.stringify(e.name)} is listed twice`);
    names.add(e.name);
    let path: string | undefined;
    if (typeof e.path === "string") {
      path = processPath(e.path, `${where}: "path"`, null);
    } else if (e.path && typeof e.path === "object" && !Array.isArray(e.path)) {
      for (const [os, value] of Object.entries(e.path)) {
        if (!FFI_PLATFORMS.has(os)) {
          throw new ConfigError(
            `${where}: "path" has unknown platform ${JSON.stringify(os)} — windows, macos or linux`,
          );
        }
        if (typeof value !== "string") throw new ConfigError(`${where}: "path.${os}" must be a string`);
        processPath(value, `${where}: "path.${os}"`, os as Platform);
        if (os === platform) path = value;
      }
    } else {
      throw new ConfigError(`${where}: "path" must be a string, or an object of paths by platform`);
    }
    const args = processArgs(e.args, `${where}: "args"`);
    if (path === undefined) continue;
    const file = path.split(/[\\/]/).pop() ?? "";
    const extension = file.includes(".") ? file.slice(file.lastIndexOf(".") + 1).toLowerCase() : "";
    if (platform === "windows" && extension !== "" && extension !== "exe") {
      throw new ConfigError(
        `${where}: "path" names a .${extension} file; on Windows only .exe programs are started, never batch files or scripts`,
      );
    }
    out.push({ name: e.name, path, ...(args !== undefined && { args }) });
  }
  return out;
}

function ffiPath(value: string, where: string): string {
  const rest = value.startsWith("$APP/") ? value.slice(5) : value.startsWith("$SYSTEM/") ? value.slice(8) : null;
  const parts = rest?.split("/") ?? [];
  const inside = parts.length > 0 && parts.every((part) => part !== "" && part !== "." && part !== "..");
  if (rest === null || !inside || /[\\:]/.test(rest) || (value.startsWith("$SYSTEM/") && parts.length !== 1)) {
    throw new ConfigError(
      `${where} must be "$APP/<a path inside the app>" or "$SYSTEM/<a library name>", not ${JSON.stringify(value)}`,
    );
  }
  return value;
}

/** `"permissions"` of sk.config.json for one platform; `undefined` when the app asks for nothing. */
export function readPermissions(raw: unknown, platform: Platform): Permissions | undefined {
  if (raw === undefined) return undefined;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new ConfigError('sk.config.json "permissions" must be an object');
  }
  const p = raw as Record<string, unknown>;
  for (const key of Object.keys(p)) {
    if (!key.startsWith("$") && !PERMISSION_KEYS.has(key)) {
      throw new ConfigError(
        `sk.config.json "permissions": unknown key ${JSON.stringify(key)} — known keys are ${[...PERMISSION_KEYS].join(", ")}`,
      );
    }
  }
  if (p.ffiAddress !== undefined && typeof p.ffiAddress !== "boolean") {
    throw new ConfigError('sk.config.json "permissions.ffiAddress" must be true or false');
  }
  if (p.ffi !== undefined && !Array.isArray(p.ffi)) {
    throw new ConfigError('sk.config.json "permissions.ffi" must be an array of { "name", "path" }');
  }
  const ffi: FfiPermission[] = [];
  const names = new Set<string>();
  for (const [i, entry] of ((p.ffi as unknown[] | undefined) ?? []).entries()) {
    const where = `sk.config.json "permissions.ffi": entry ${i}`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new ConfigError(`${where} must be { "name", "path" }`);
    }
    const e = entry as Record<string, unknown>;
    const extra = Object.keys(e).filter((key) => !FFI_PERMISSION_KEYS.has(key));
    if (extra.length) {
      throw new ConfigError(`${where} has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")}`);
    }
    if (typeof e.name !== "string" || !/^[\w.-]+$/.test(e.name)) {
      throw new ConfigError(`${where}: "name" must be letters, digits, ".", "_" or "-": it is what dlopen() takes`);
    }
    if (names.has(e.name)) throw new ConfigError(`${where}: the name ${JSON.stringify(e.name)} is listed twice`);
    names.add(e.name);
    let path: string | undefined;
    if (typeof e.path === "string") {
      path = ffiPath(e.path, `${where}: "path"`);
    } else if (e.path && typeof e.path === "object" && !Array.isArray(e.path)) {
      for (const [os, value] of Object.entries(e.path)) {
        if (!FFI_PLATFORMS.has(os)) {
          throw new ConfigError(
            `${where}: "path" has unknown platform ${JSON.stringify(os)} — windows, macos or linux`,
          );
        }
        if (typeof value !== "string") throw new ConfigError(`${where}: "path.${os}" must be a string`);
        ffiPath(value, `${where}: "path.${os}"`);
        if (os === platform) path = value;
      }
    } else {
      throw new ConfigError(`${where}: "path" must be a string, or an object of paths by platform`);
    }
    if (path !== undefined) ffi.push({ name: e.name, path });
  }
  return {
    ffi,
    ffiAddress: p.ffiAddress === true,
    process: readProcess(p.process, platform),
    fs: readFs(p.fs, platform),
    serial: readSerial(p.serial, platform),
    hid: readHid(p.hid),
    usb: readUsb(p.usb),
    network: readNetwork(p.network),
    media: readMedia(p.media),
  };
}

export function nativeSvelteRenderer(config: unknown): boolean {
  if (config === undefined) return false;
  if (config && typeof config === "object" && !Array.isArray(config)) {
    for (const key of Object.keys(config)) {
      if (key !== "renderer") throw new ConfigError(`Unknown sk.config.json setting svelte.${key}.`);
    }
    const mode = (config as { renderer?: unknown }).renderer;
    if (mode === undefined || mode === "dom") return false;
    if (mode === "native") return true;
  }
  throw new ConfigError('Set svelte.renderer to "dom" or "native" in sk.config.json.');
}

export const VITE_CONFIG_FILES = ["js", "mjs", "ts", "cjs", "mts", "cts"].map((ext) => `vite.config.${ext}`);

export function viteConfigFile(appRoot: string): string | undefined {
  return VITE_CONFIG_FILES.map((name) => join(appRoot, name)).find((path) =>
    statSync(path, { throwIfNoEntry: false })?.isFile(),
  );
}

export function resolveApp(target: string): { appRoot: string; entry: string } {
  const abs = resolve(target);
  if (!existsSync(abs)) throw new ConfigError(`${target}: no such file or directory`);
  if (statSync(abs).isDirectory()) {
    for (const rel of ENTRY_CANDIDATES) {
      const entry = join(abs, rel);
      if (existsSync(entry)) return { appRoot: abs, entry };
    }
    throw new ConfigError(
      `${target}: no entry module — looked for ${ENTRY_CANDIDATES.join(", ")}. Pass the entry file instead.`,
    );
  }
  if (basename(abs) === "sk.config.json") return resolveApp(dirname(abs));
  const srcDir = dirname(abs);
  const appRoot = srcDir.endsWith(`${sep}src`) ? dirname(srcDir) : srcDir;
  return { appRoot, entry: abs };
}

export function sanitizeExeName(name: string): string {
  let s = name
    .replace(/[<>:"/\\|?*\u0000-\u001f]/g, "")
    .trim()
    .replace(/[. ]+$/, "");
  if (/^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i.test(s)) s += "-app";
  return s.slice(0, 120);
}

function readJson(path: string): Record<string, unknown> {
  let text: string;
  try {
    text = readFileSync(path, "utf8");
  } catch (e) {
    throw new ConfigError(`${path}: ${(e as Error).message}`);
  }
  try {
    const v = JSON.parse(text);
    if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error("not a JSON object");
    return v as Record<string, unknown>;
  } catch (e) {
    throw new ConfigError(`${path}: ${(e as Error).message}`);
  }
}

const str = (v: unknown, where: string): string | undefined => {
  if (v === undefined) return undefined;
  if (typeof v !== "string") throw new ConfigError(`${where} must be a string`);
  return v.trim() || undefined;
};

export function assetSettings(raw: Record<string, unknown>, appRoot: string, warnings: string[]) {
  let assets = ["assets"];
  const assetsDeclared = raw.assets !== undefined;
  if (assetsDeclared) {
    if (!Array.isArray(raw.assets) || raw.assets.some((a) => typeof a !== "string" || !a.trim())) {
      throw new ConfigError('sk.config.json "assets" must be an array of non-empty strings (directories or globs)');
    }
    assets = (raw.assets as string[]).map((a) => a.trim());
  }

  // Vite's `publicDir`, opt-in here: on by default it would re-key a package that already ships a public/ directory.
  let publicDir: string | null = null;
  if (raw.publicDir !== undefined && raw.publicDir !== false) {
    const p =
      typeof raw.publicDir === "string"
        ? raw.publicDir.trim().replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/+$/, "")
        : "";
    if (!p || p.startsWith("/") || /^[a-zA-Z]:/.test(p) || p.split("/").includes("..")) {
      throw new ConfigError(
        'sk.config.json "publicDir" must be a directory relative to the app root, inside it (or false)',
      );
    }
    const abs = join(appRoot, p);
    if (!existsSync(abs) || !statSync(abs).isDirectory()) {
      warnings.push(
        `sk.config.json "publicDir": ${JSON.stringify(p)} is not a directory — nothing is packaged from it`,
      );
    }
    publicDir = p;
  }
  return { assets, assetsDeclared, publicDir };
}

/** A config override changes configuration only; entry and relative assets keep the target's app root. */
export function loadAppConfig(
  target: string,
  options: { configPath?: string | undefined; platform?: Platform | undefined } = {},
): AppConfig {
  const { appRoot, entry } = resolveApp(target);
  if (options.configPath !== undefined && !options.configPath.trim()) throw new ConfigError("--config needs a path");
  const configPath = options.configPath === undefined ? join(appRoot, "sk.config.json") : resolve(options.configPath);
  const has = existsSync(configPath);
  if (options.configPath !== undefined && !has) throw new ConfigError(`${configPath}: no such config file`);
  const raw = has ? readJson(configPath) : {};
  nativeSvelteRenderer(raw.svelte);
  const where = (k: string) => `sk.config.json ${k}`;
  const warnings: string[] = [];

  for (const key of Object.keys(raw)) {
    if (key.startsWith("$") || TOP_LEVEL.has(key)) continue;
    warnings.push(`sk.config.json: unknown key ${JSON.stringify(key)} (ignored by sk build)`);
  }

  const name = str(raw.name, where('"name"')) ?? basename(appRoot);
  const launch = readLaunch(raw, name);
  if (launch.protocols.length && !launch.singleInstance) {
    warnings.push(
      'sk.config.json declares "protocols" without "singleInstance": every link to them will start a new instance of the app',
    );
  }
  const win = raw.window && typeof raw.window === "object" ? (raw.window as Record<string, unknown>) : {};
  checkWindowPlacement(win, warnings);
  const title = typeof win.title === "string" && win.title.trim() ? win.title.trim() : undefined;
  const productName = str(raw.productName, where('"productName"')) ?? title ?? name;

  let version = str(raw.version, where('"version"'));
  let versionFrom: AppConfig["versionFrom"] = "sk.config.json";
  if (!version) {
    const pkgPath = join(appRoot, "package.json");
    const pkgVersion = existsSync(pkgPath) ? readJson(pkgPath).version : undefined;
    if (typeof pkgVersion === "string" && pkgVersion.trim()) {
      version = pkgVersion.trim();
      versionFrom = "package.json";
    } else {
      version = "0.0.0";
      versionFrom = "default";
      warnings.push('no version: set sk.config.json "version" (or package.json "version") — stamping 0.0.0');
    }
  }
  try {
    numericVersion(version);
  } catch (e) {
    throw new ConfigError(`${versionFrom} "version": ${(e as Error).message}`);
  }

  const { assets, assetsDeclared, publicDir } = assetSettings(raw, appRoot, warnings);
  const packs = parsePacks(raw.packs);
  if (raw.define !== undefined && (!raw.define || typeof raw.define !== "object" || Array.isArray(raw.define))) {
    throw new ConfigError('sk.config.json "define" must be an object of { "NAME": value }');
  }

  if (raw.publishDevtools !== undefined && typeof raw.publishDevtools !== "boolean") {
    throw new ConfigError('sk.config.json "publishDevtools" must be true or false');
  }
  const publishDevtools = raw.publishDevtools === true;
  if (raw.publishJit !== undefined && typeof raw.publishJit !== "boolean") {
    throw new ConfigError('sk.config.json "publishJit" must be true or false');
  }
  const publishJit = raw.publishJit !== false;
  if (raw.publishSingleFile !== undefined && typeof raw.publishSingleFile !== "boolean") {
    throw new ConfigError('sk.config.json "publishSingleFile" must be true or false');
  }
  if (raw.trim !== undefined && typeof raw.trim !== "boolean") {
    throw new ConfigError('sk.config.json "trim" must be true or false');
  }
  const keep = readFeatures(raw.keep, "keep");
  const remove = readFeatures(raw.remove, "remove");
  const both = keep.find((name) => remove.includes(name));
  if (both) throw new ConfigError(`sk.config.json has ${JSON.stringify(both)} in both "keep" and "remove"`);
  if (raw.trim !== true && (keep.length || remove.length))
    warnings.push('sk.config.json "keep" and "remove" change nothing without "trim": true or sk publish --trim');
  if (raw.aot !== undefined && typeof raw.aot !== "boolean") {
    throw new ConfigError('sk.config.json "aot" must be true or false');
  }
  if (raw.intl !== undefined && !INTL_MODES.includes(raw.intl as IntlMode)) {
    throw new ConfigError('sk.config.json "intl" must be "full" (every locale) or "invariant" (the root locale only)');
  }
  const intl: IntlMode = raw.intl === "invariant" ? "invariant" : "full";
  if (raw.memory !== undefined && !MEMORY_MODES.includes(raw.memory as MemoryMode)) {
    throw new ConfigError(
      'sk.config.json "memory" must be "default" or "low" (a smaller footprint, slower allocation)',
    );
  }
  const memory: MemoryMode = raw.memory === "low" ? "low" : "default";
  if (raw.textRendering !== undefined && !TEXT_RENDERING_MODES.includes(raw.textRendering as TextRenderingMode)) {
    throw new ConfigError(
      'sk.config.json "textRendering" must be "skathi-mode" (grayscale, as macOS draws text) or "optimized" (the platform\'s rasterizer)',
    );
  }
  const textRendering = raw.textRendering as TextRenderingMode | undefined;
  if (raw.gpu !== undefined && !GPU_PREFERENCES.includes(raw.gpu as GpuPreference)) {
    throw new ConfigError('sk.config.json "gpu" must be "default", "low-power" or "high-performance"');
  }
  const gpu = raw.gpu as GpuPreference | undefined;
  if (raw.edition !== undefined && !isEdition(raw.edition)) {
    throw new ConfigError(
      `sk.config.json "edition" must be ${variantList(EDITIONS.map((e) => JSON.stringify(e)))}; leave it out for "desktop"`,
    );
  }
  const edition = isEdition(raw.edition) ? raw.edition : DESKTOP;
  const permissions = readPermissions(raw.permissions, options.platform ?? currentPlatform());

  const windows: WindowsConfig = {};
  if (raw.windows !== undefined) {
    if (!raw.windows || typeof raw.windows !== "object" || Array.isArray(raw.windows)) {
      throw new ConfigError('sk.config.json "windows" must be an object');
    }
    const w = raw.windows as Record<string, unknown>;
    for (const key of Object.keys(w)) {
      if (key.startsWith("$")) continue;
      if (REMOVED_WINDOWS_KEYS.has(key)) {
        throw new ConfigError(`sk.config.json "windows.${key}": ${PARTS_NOT_SELECTABLE}`);
      }
      if (!WINDOWS_KEYS.has(key)) {
        throw new ConfigError(
          `sk.config.json "windows": unknown key ${JSON.stringify(key)} — known keys are ${[...WINDOWS_KEYS].join(", ")}`,
        );
      }
    }
    windows.exeName = str(w.exeName, where("windows.exeName"));
    windows.icon = str(w.icon, where("windows.icon"));
    windows.company = str(w.company, where("windows.company"));
    windows.copyright = str(w.copyright, where("windows.copyright"));
    windows.description = str(w.description, where("windows.description"));
    if (w.sign !== undefined) windows.sign = parseWindowsSigning(w.sign, appRoot);
    if (w.console !== undefined) {
      if (typeof w.console !== "boolean")
        throw new ConfigError('sk.config.json "windows.console" must be true or false');
      windows.console = w.console;
    }
    if (w.shaderModel !== undefined) {
      if (!SHADER_MODELS.includes(w.shaderModel as ShaderModel))
        throw new ConfigError(
          `sk.config.json "windows.shaderModel" must be one of ${SHADER_MODELS.map((m) => `"${m}"`).join(", ")}`,
        );
      windows.shaderModel = w.shaderModel as ShaderModel;
    }
  }

  if (raw.colorPicker !== undefined && raw.colorPicker !== "builtin" && raw.colorPicker !== "system") {
    throw new ConfigError(
      'sk.config.json "colorPicker" must be "builtin" (the in-window picker) or "system" (the OS dialog)',
    );
  }

  if (raw.input !== undefined) {
    const input = raw.input as Record<string, unknown> | null;
    if (!input || typeof input !== "object" || Array.isArray(input)) {
      throw new ConfigError('sk.config.json "input" must be an object: { "wheelScrollScale": <number> }');
    }
    const extra = Object.keys(input).filter((k) => k !== "wheelScrollScale" && k !== "smoothWheel");
    if (extra.length) {
      throw new ConfigError(
        `sk.config.json "input" has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")}. Use wheelScrollScale or smoothWheel.`,
      );
    }
    if (input.smoothWheel !== undefined && typeof input.smoothWheel !== "boolean") {
      throw new ConfigError('Set sk.config.json "input.smoothWheel" to true or false');
    }
    const scale = input.wheelScrollScale;
    if (scale !== undefined && (typeof scale !== "number" || !Number.isFinite(scale) || scale <= 0)) {
      throw new ConfigError(
        'sk.config.json "input.wheelScrollScale" must be a number above 0 (1 scrolls as a browser does)',
      );
    }
  }

  if (raw.effects !== undefined) {
    const effects = raw.effects as Record<string, unknown> | null;
    if (!effects || typeof effects !== "object" || Array.isArray(effects)) {
      throw new ConfigError('sk.config.json "effects" must be an object: { "prewarm": true | false | ["name", …] }');
    }
    const extra = Object.keys(effects).filter((k) => k !== "prewarm" && k !== "cache");
    if (extra.length) {
      throw new ConfigError(
        `sk.config.json "effects" has unknown key(s) ${extra.map((k) => JSON.stringify(k)).join(", ")}; the supported key is prewarm`,
      );
    }
    if (effects.cache !== undefined) {
      if (typeof effects.cache !== "boolean")
        throw new ConfigError('Remove the obsolete "effects.cache" setting from sk.config.json');
      delete effects.cache;
    }
    const prewarm = effects.prewarm;
    const names = Array.isArray(prewarm) && prewarm.every((n) => typeof n === "string" && n !== "");
    if (prewarm !== undefined && typeof prewarm !== "boolean" && !names) {
      throw new ConfigError(
        'sk.config.json "effects.prewarm" must be true, false or a list of effect names (as `--shading` names them)',
      );
    }
  }

  if (raw.httpCache !== undefined && raw.httpCache !== false) {
    const c = raw.httpCache as Record<string, unknown> | null;
    const mb = c && typeof c === "object" ? c.maxMB : undefined;
    if (typeof mb !== "number" || !(mb >= 0)) {
      throw new ConfigError('sk.config.json "httpCache" must be false or { "maxMB": <MB, 0 = no cache> }');
    }
  }

  const exeName = sanitizeExeName(windows.exeName ?? productName) || sanitizeExeName(name) || "app";
  let iconPath: string | null = null;
  if (windows.icon) {
    iconPath = isAbsolute(windows.icon) ? windows.icon : join(appRoot, windows.icon);
    if (!existsSync(iconPath)) throw new ConfigError(`sk.config.json "windows.icon": ${iconPath} does not exist`);
  }
  const macos = readMacos(
    raw.macos,
    appRoot,
    { id: launch.id, productName, name, icon: iconPath, copyright: windows.copyright },
    warnings,
  );
  if (options.platform === "macos") {
    if (!macos.iconPath) {
      warnings.push(
        'no icon: set sk.config.json "macos.icon" (or "windows.icon") to a square .png or an .icns — the app gets the generic macOS icon',
      );
    }
  } else if (options.platform !== "linux" && !windows.icon) {
    warnings.push(
      'no icon: set sk.config.json "windows.icon" to an .ico or a square .png — the exe gets the default Windows icon',
    );
  }

  return {
    appRoot,
    entry,
    configPath: has ? configPath : null,
    raw,
    name,
    productName,
    version,
    versionFrom,
    assets,
    assetsDeclared,
    publicDir,
    packs,
    publishDevtools,
    publishJit,
    publishSingleFile: raw.publishSingleFile === true,
    trim: raw.trim === true,
    keep,
    remove,
    intl,
    memory,
    textRendering,
    gpu,
    permissions,
    edition,
    aot: raw.aot === true,
    windows,
    macos,
    exeName,
    iconPath,
    id: launch.id,
    launch,
    platforms: readPlatforms(raw.platforms),
    warnings,
  };
}

/** Which names exist is the workload's to say (trim/plan.ts). */
function readFeatures(raw: unknown, key: "keep" | "remove"): string[] {
  if (raw === undefined) return [];
  if (!Array.isArray(raw) || !raw.every((name): name is string => typeof name === "string" && !!name.trim())) {
    throw new ConfigError(`sk.config.json "${key}" must be a list of feature names, such as ["webgpu"]`);
  }
  return [...new Set(raw.map((name) => name.trim()))];
}

/** `window.x`/`y`/`center`/`monitor`: the host would advise and open centred on the primary monitor. */
function checkWindowPlacement(win: Record<string, unknown>, warnings: string[]): void {
  for (const key of ["x", "y"] as const) {
    const v = win[key];
    if (v !== undefined && (typeof v !== "number" || !Number.isFinite(v))) {
      throw new ConfigError(
        `sk.config.json "window.${key}" must be a number: CSS px from the left/top of the monitor's work area`,
      );
    }
  }
  if (win.center !== undefined && typeof win.center !== "boolean") {
    throw new ConfigError('sk.config.json "window.center" must be true or false');
  }
  const m = win.monitor;
  const index = typeof m === "number" && Number.isInteger(m) && m >= 0;
  if (m !== undefined && m !== "primary" && m !== "cursor" && !index) {
    throw new ConfigError(
      `sk.config.json "window.monitor" must be "primary", "cursor" or a monitor index (0, 1, …), not ${JSON.stringify(m)}`,
    );
  }
  if (win.center === true && (win.x !== undefined || win.y !== undefined)) {
    warnings.push(
      'sk.config.json "window.center": true and "window.x"/"y" both place the window; it opens centred. Remove one of them',
    );
  }
}

const PLATFORM_NAMES: readonly Platform[] = ["windows", "macos", "linux"];

function readPlatforms(v: unknown): Platform[] | null {
  if (v === undefined) return null;
  if (!Array.isArray(v) || !v.length || !v.every((p): p is Platform => PLATFORM_NAMES.includes(p as Platform))) {
    throw new ConfigError(`sk.config.json "platforms" must be a non-empty list of ${PLATFORM_NAMES.join(", ")}`);
  }
  return [...new Set(v)];
}
