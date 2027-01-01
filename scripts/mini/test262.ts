import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { expanded } from "./expanded";

const revision = "3bdf15a6e251c469fea90cc613486b84272785a7";

export function checkout(cache: string): string {
  if (process.env.TEST262_DIR) return resolve(process.env.TEST262_DIR);
  const root = join(cache, "test262-" + revision);
  if (!existsSync(root)) {
    console.log("Fetching tc39/test262 " + revision);
    execFileSync(
      "git",
      [
        "clone",
        "--quiet",
        "--depth=1",
        "-c",
        "core.longpaths=true",
        "-c",
        "core.autocrlf=false",
        "--revision=" + revision,
        "https://github.com/tc39/test262.git",
        root,
      ],
      { stdio: "inherit" },
    );
  }
  const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
  if (head !== revision)
    throw Error("Unexpected Test262 revision in " + root + ". Set TEST262_DIR to a trusted checkout.");
  return root;
}

const smoke = [
  "Array/prototype/at/returns-undefined-for-holes-in-sparse-arrays.js",
  "Array/prototype/concat/S15.4.4.4_A1_T1.js",
  "Array/prototype/copyWithin/fill-holes.js",
  "Array/prototype/fill/fill-values.js",
  "BigInt/asIntN/arithmetic.js",
  "DataView/prototype/getBigInt64/index-is-out-of-range.js",
  "DataView/prototype/setUint32/index-check-before-value-conversion.js",
  "DataView/prototype/setUint32/index-is-out-of-range.js",
  "DataView/prototype/setUint32/length.js",
  "DataView/prototype/setUint32/name.js",
  "DataView/prototype/setUint32/negative-byteoffset-throws.js",
  "DataView/prototype/setUint32/range-check-after-value-conversion.js",
  "JSON/stringify/replacer-array-duplicates.js",
  "Map/prototype/forEach/iterates-values-deleted-then-readded.js",
  "Map/prototype/set/append-new-values-normalizes-zero-key.js",
  "Math/imul/results.js",
  "Number/isNaN/arg-is-not-number.js",
  "Object/fromEntries/evaluation-order.js",
  "Object/is/not-same-value-x-y-number.js",
  "Reflect/has/symbol-property.js",
  "Set/prototype/add/nan-values-are-equivalent.js",
  "String/prototype/codePointAt/return-utf16-decode.js",
  "String/prototype/includes/this-is-null-throws.js",
  "Symbol/for/retrieve-value.js",
  "Uint8Array/fromHex/results.js",
];

function strings(value: unknown): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || !value.every((item: unknown) => typeof item === "string"))
    throw Error("Expected a list of strings in Test262 metadata");
  return value;
}

export type Variant = { id: string; source: string; async?: boolean } | { id: string; skip: string };

const asyncProbe = `globalThis.__sk_aot_probe = "pending";
function print(message) {
    const complete = message === "Test262:AsyncTestComplete";
    if (!complete && !String(message).startsWith("Test262:AsyncTestFailure:")) return;
    if (globalThis.__sk_aot_probe !== "pending") globalThis.__sk_aot_probe = "Test262: duplicate $DONE";
    else globalThis.__sk_aot_probe = complete ? "pass" : message;
}`;

export function* variants(
  id: string,
  text: string,
  harness: (name: string) => string,
  includeAsync = false,
): Generator<Variant> {
  const header = text.match(/\/\*---([\s\S]*?)---\*\//)?.[1];
  if (!header) throw Error("Missing Test262 metadata in " + id);
  const meta: unknown = Bun.YAML.parse(header);
  if (!meta || typeof meta !== "object" || Array.isArray(meta)) throw Error("Invalid Test262 metadata in " + id);
  const flags = strings("flags" in meta ? meta.flags : undefined);
  if (flags.includes("noStrict") && flags.includes("onlyStrict")) throw Error("Conflicting Test262 modes in " + id);
  const supported = ["onlyStrict", "noStrict", "generated"];
  if (includeAsync) supported.push("async");
  const unsupported = flags.find((flag) => !supported.includes(flag));
  if ("negative" in meta || unsupported) {
    yield { id, skip: unsupported ?? "negative" };
    return;
  }
  const includes = strings("includes" in meta ? meta.includes : undefined);
  for (const name of includes) {
    if (!/^[\w.-]+\.js$/.test(name)) throw Error("Invalid Test262 harness name in " + id);
  }
  const asynchronous = flags.includes("async");
  const parts = ["assert.js", "sta.js"].map(harness);
  if (asynchronous) parts.push(asyncProbe, harness("doneprintHandle.js"));
  const script = [...parts, ...includes.map(harness), text].join("\n");
  if (/\$262\b/.test(script)) {
    yield { id, skip: "$262" };
    return;
  }
  const completion = asynchronous ? "" : '\n;globalThis.__sk_aot_probe = "pass";\n';
  // The AOT frontend enforces strict mode in ESM. A .cjs entry preserves the directive.
  for (const strict of [false, true]) {
    if (flags.includes(strict ? "noStrict" : "onlyStrict")) continue;
    yield {
      id: id + (strict ? " strict" : " sloppy"),
      source: (strict ? '"use strict";\n' : "") + script + completion,
      ...(asynchronous && { async: true }),
    };
  }
}

export function* test262(
  root: string,
  patterns: string[],
  includeExpanded = false,
  includeAsync = false,
): Generator<Variant> {
  const cwd = join(root, "test", "built-ins");
  const files = new Set<string>();
  for (const pattern of patterns.length ? patterns : smoke) {
    if (pattern.includes("..") || /[:\\]|^\//.test(pattern)) throw Error("Use a glob relative to test/built-ins");
    const names = Array.from(new Bun.Glob(pattern).scanSync({ cwd, onlyFiles: true }))
      .map((name) => name.replaceAll("\\", "/"))
      .filter((name) => name.endsWith(".js") && !name.includes("_FIXTURE"));
    if (!names.length) throw Error("No Test262 built-ins match " + pattern);
    for (const name of names) files.add(name);
  }
  const cache = new Map<string, string>();
  function harness(name: string) {
    const source = cache.get(name) ?? readFileSync(join(root, "harness", name), "utf8");
    cache.set(name, source);
    return source;
  }
  for (const name of [...files].sort()) {
    yield* variants(name, readFileSync(join(cwd, name), "utf8"), harness, includeAsync);
  }
  if (includeExpanded) {
    for (const id of expanded) yield* variants(id, readFileSync(join(root, "test", id), "utf8"), harness, includeAsync);
  }
}
