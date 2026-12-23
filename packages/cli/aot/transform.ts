// opaque-host-v1: the production bundle, wrapped so the host's globals are opaque inputs to the
// native frontend. It must not assume that this host's URL, fetch, WebSocket or Blob have Bun's
// layouts or helpers; the host binds `__SK_AOT_HOST__` to the realm's globalThis before the entry runs.
import HOST_TABLE from "./host-globals.json";

export const TRANSFORM = "opaque-host-v1";
export const PRELUDES_TRANSFORM = "opaque-host-preludes-v2";
export const CLOSED_PRELUDES_TRANSFORM = "opaque-host-closed-preludes-v3";
/** A worker's or worklet module's own image: `nativeInput` of its bundle alone, without preludes. */
export const SCRIPT_TRANSFORM = "opaque-host-script-v1";
export const APP_FILE = "app.prod.js";
export type PreludeScripts = readonly [string, string];

export interface BuiltinEntry {
  holder: string;
  origin: string;
  isSymbolName: boolean;
  name: string;
}

/** The host-implemented globals of a builtin table dump: what host-globals.json records. */
export function hostGlobalsFromTable(entries: BuiltinEntry[]): string[] {
  return [
    ...new Set(
      entries
        .filter(
          (entry) =>
            entry.holder === "GlobalThis" &&
            entry.origin === "Host" &&
            !entry.isSymbolName &&
            /^[A-Za-z_$][\w$]*$/.test(entry.name),
        )
        .map((entry) => entry.name),
    ),
  ].sort();
}

/** Browser globals this host provides that the table does not describe as host APIs. */
const BROWSER_GLOBALS = [
  "Object",
  "console",
  "window",
  "self",
  "document",
  "navigator",
  "location",
  "performance",
  "requestAnimationFrame",
  "cancelAnimationFrame",
  "ResizeObserver",
  "MutationObserver",
  "IntersectionObserver",
  "PressureObserver",
  "PressureRecord",
  "Image",
  "Audio",
  "AudioContext",
  "OffscreenCanvas",
  "Path2D",
  "ImageData",
  "createImageBitmap",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "matchMedia",
  "getComputedStyle",
];

/** Bound only in a script that mentions them: reading one that was trimmed out of the host logs a message. */
const TRIMMABLE_GLOBALS: Readonly<Record<string, RegExp>> = { AudioContext: /\bAudioContext\b/ };

// Browser bundles can probe CommonJS, including Bun's own helper for dynamic require().
// Resolve those probes on the embedding realm. A bare require in the native frontend
// selects Bun's ModuleRequire builtin, whose module loader a browser host does not install.
const COMMONJS_GLOBALS = ["require", "module", "exports"];

export const TABLE_ID: string = HOST_TABLE.table;

export function opaqueGlobals(tableGlobals: readonly string[] = HOST_TABLE.names): string[] {
  return [...new Set([...tableGlobals, ...BROWSER_GLOBALS, ...COMMONJS_GLOBALS])].sort();
}

/** A builtin global stays read-only unless the image spells out an assignment to it; writes through
 * `__sk_host` (the runtime wraps setTimeout and WebSocket) are not spelled out, so this dead branch is. */
function openHostGlobals(names: readonly string[]): string {
  const host = new Set(HOST_TABLE.names);
  const opened = names.filter((name) => host.has(name));
  return `if (__SK_AOT_HOST__ === undefined) {\n${opened.map((name) => `globalThis.${name} = undefined;`).join("\n")}\n}\n`;
}

/** A worker assigns its handlers as bare globals (`onmessage = …`), so its image reads and writes them on the
 * global itself instead of a binding captured before the script ran. */
const eventHandler = (name: string) => /^on[a-z]+$/.test(name);

function hostScope(source: string, names: readonly string[], classic = false, liveHandlers = false): [string, string] {
  const start = classic ? "(function(__sk_host) {" : "{\nconst __sk_host = __SK_AOT_HOST__;";
  const bound = names.filter(
    (name) => !(liveHandlers && eventHandler(name)) && (TRIMMABLE_GLOBALS[name]?.test(source) ?? true),
  );
  const prefix = `// ${TRANSFORM}: stable host API references are opaque inputs.\n${openHostGlobals(names)}${start}\nconst globalThis = __sk_host;\nconst {${bound.join(",")}} = __sk_host;\n{\n`;
  return [prefix, classic ? "\n}\n})(__SK_AOT_HOST__);\n" : "\n}\n}\n"];
}

const OWN_VAR_SCOPE = new Set(["FunctionDeclaration", "FunctionExpression", "ArrowFunctionExpression", "StaticBlock"]);

function patternNames(node: unknown, out: Set<string>): void {
  if (!node || typeof node !== "object") return;
  const n = node as { type?: string; name?: string; [key: string]: unknown };
  switch (n.type) {
    case "Identifier":
      if (n.name) out.add(n.name);
      return;
    case "ObjectPattern":
      for (const p of n.properties as unknown[]) {
        const prop = p as { type: string; value?: unknown; argument?: unknown };
        patternNames(prop.type === "RestElement" ? prop.argument : prop.value, out);
      }
      return;
    case "ArrayPattern":
      for (const e of n.elements as unknown[]) patternNames(e, out);
      return;
    case "RestElement":
      patternNames(n.argument, out);
      return;
    case "AssignmentPattern":
      patternNames(n.left, out);
      return;
  }
}

/** The names a script's `var`s bind in the scope it is wrapped in: they hoist out of blocks, not functions. */
export function hoistedVarNames(source: string): Set<string> {
  const out = new Set<string>();
  const visit = (node: unknown): void => {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) {
      for (const child of node) visit(child);
      return;
    }
    const n = node as { type?: string; kind?: string; declarations?: { id: unknown }[] };
    if (n.type && OWN_VAR_SCOPE.has(n.type)) return;
    if (n.type === "VariableDeclaration" && n.kind === "var")
      for (const d of n.declarations ?? []) patternNames(d.id, out);
    for (const value of Object.values(node)) if (value && typeof value === "object") visit(value);
  };
  // Loaded here, not at the top: the bundler imports this module for `opaqueGlobals` alone.
  const { parseAst } = require("vite") as typeof import("vite");
  visit(parseAst(source).body);
  return out;
}

export function opaqueHost(source: string, names: readonly string[] = opaqueGlobals()): string {
  const [prefix, suffix] = hostScope(source, names);
  return prefix + source + suffix;
}

/** The host binds globals before the entry that the preludes probe with `typeof`. An open image admits them only
 * if it may load code it has not seen, which an app that evaluates no text of its own would not; this dead branch
 * does, as every app that imports the runtime already does. */
const admitHostCode = "if (__SK_AOT_HOST__ === undefined) Function();\n";

/**
 * Each script captures its host globals after the preceding script has installed them. `file` names the
 * main script's section: the app bundle, or a worker's or worklet module's bundle (its asset key).
 */
export function nativeInput(source: string, preludes?: PreludeScripts, closed = false, file = APP_FILE) {
  const scripts = preludes
    ? [
        { file: "sk://prelude.js", source: preludes[0], classic: true },
        { file: "sk://window.js", source: preludes[1], classic: true },
      ]
    : [];
  scripts.push({ file, source, classic: false });
  const names = opaqueGlobals();
  let code = closed ? "" : admitHostCode;
  let byteOffset = Buffer.byteLength(code);
  const sections = scripts.map(({ classic, ...script }) => {
    // A script's own `var` shadows the global anyway; a host binding of that name would be a redeclaration.
    const own = hoistedVarNames(script.source);
    const [prefix, suffix] = hostScope(
      script.source,
      names.filter((name) => !own.has(name)),
      classic,
      file !== APP_FILE,
    );
    byteOffset += Buffer.byteLength(prefix);
    code += prefix;
    // The engine names a frame in this script by its line in `code`; `lineOffset` turns that into the script's own.
    const section = { ...script, byteOffset, lineOffset: code.split("\n").length - 1 };
    code += script.source + suffix;
    byteOffset += Buffer.byteLength(script.source) + Buffer.byteLength(suffix);
    return section;
  });
  return { code, sections };
}
