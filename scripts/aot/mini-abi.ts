import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { entry, hostTable } from "./mini-host";
import { join, resolve } from "node:path";
import { loadPin, verifyEngine, verifyTable, webkitDirectory } from "./toolchain";

const root = resolve(import.meta.dir, "../..");
const table = join(root, "tools/sk-aot/.cache/table");
const pin = loadPin();
verifyEngine(root, pin);
await verifyTable(table, root, pin);
const dump: unknown = JSON.parse(readFileSync(join(table, "aot_builtin_table.json"), "utf8"));
if (typeof dump !== "object" || !dump || !("entries" in dump) || !Array.isArray(dump.entries))
  throw Error("Missing builtins in the pinned AOT table");
const rows = dump.entries.map(entry);
const entries = rows.map((entry) => {
  // GlobalThis_Performance is the constructor, GlobalThis_performance the instance.
  return entry.token.startsWith("GlobalThis_") && entry.kind === "Constructor"
    ? entry.token + "Constructor"
    : entry.token;
});

if (!("classes" in dump) || !Array.isArray(dump.classes)) throw Error("Missing classes in the pinned AOT table");
const classes = dump.classes.map((entry: unknown, i: number) => {
  if (typeof entry !== "object" || !entry || !("token" in entry) || typeof entry.token !== "string")
    throw Error("Invalid AOT class at " + i);
  return entry.token;
});
const classParents = dump.classes.map((entry: unknown, i: number) => {
  if (typeof entry !== "object" || !entry || !("parent" in entry)) throw Error("Missing AOT class parent at " + i);
  if (entry.parent === null) return "u16::MAX";
  const index = typeof entry.parent === "string" ? classes.indexOf(entry.parent) : -1;
  if (index < 0) throw Error("Invalid AOT class parent at " + i);
  return String(index);
});

const header = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/aot/AOTSchemaEntryEnums.h"), "utf8");
const types = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/JSType.h"), "utf8");
const tags = Array.from(types.matchAll(/^\s*macro\((\w+)Type,/gm), (m) => m[1] ?? "");
if (tags[0] !== "Cell" || tags.length > 256) throw Error("Invalid JSType table");
const records = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/AOTRuntimeRecords.h"), "utf8");
const slotTable = /#define FOR_EACH_AOT_SLOT_KIND\(v\)([\s\S]+?)\r?\n\r?\n/.exec(records)?.[1] ?? "";
const slotKinds = Array.from(slotTable.matchAll(/^\s*v\((\w+),/gm), (m) => m[1] ?? "");
if (slotKinds[0] !== "Empty" || slotKinds.length > 256) throw Error("Invalid AOT slot table");
const declared = readFileSync(
  join(webkitDirectory(root), "include/JavaScriptCore/aot/AOTSchemaDeclaredEnums.h"),
  "utf8",
);
function declaredEnum(name: string): string[] {
  const body = new RegExp("enum class " + name + " : uint8_t \\{([^}]*)\\}").exec(declared)?.[1];
  const values = body?.split(",").map((s) => s.trim());
  if (!values?.length || values.some((value) => !/^\w+$/.test(value))) throw Error("Invalid AOT enum " + name);
  return values;
}
const errorKinds = declaredEnum("ErrorKind");
function linkConstants(file: string, marker: string, item: string): string[] {
  const source = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore", file), "utf8");
  const section = source.split("#define " + marker)[1]?.split(/\r?\n\r?\n/)[0];
  if (!section) throw Error("Missing " + marker + " in " + file);
  return Array.from(section.matchAll(new RegExp("^\\s*" + item + "\\((\\w+),", "gm")), (m) => m[1] ?? "");
}
const linkTimeConstants = [
  ...linkConstants("JSCBuiltins.h", "JSC_FOREACH_BUILTIN_LINK_TIME_CONSTANT(", "macro"),
  ...linkConstants("LinkTimeConstant.h", "JSC_FOREACH_LINK_TIME_CONSTANTS(", "v"),
];
if (!linkTimeConstants.includes("Promise") || linkTimeConstants.some((name) => !name))
  throw Error("Invalid link-time constant table");
const builtinIDs = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/AOTBuiltinIDs.h"), "utf8");
const boxed = /enum class BuiltinBoxedStub : uint8_t \{([^}]*)\}/.exec(builtinIDs)?.[1]?.match(/\w+/g);
if (!boxed?.length) throw Error("Missing boxed builtin names");
const boxedIDs = boxed.map((name) => {
  const row = rows.find(
    (r) =>
      (r.kind === "Method" || r.kind === "Function" || r.kind === "Accessor") &&
      (r.token === name || r.token.replace(/Prototype(?=[A-Z])/, "") === name),
  );
  if (!row) throw Error("Missing boxed method " + name);
  return row.id;
});
const opcodes = /enum class Opcode : uint16_t \{([^}]*)\}/.exec(header)?.[1]?.match(/\w+/g);
if (!opcodes?.length) throw Error("Invalid AOT opcodes");
const operations = /enum class RuntimeOperation : uint16_t \{([^}]*)\}/
  .exec(header)?.[1]
  ?.split(",")
  .map((s) => s.trim());
if (!operations?.length || operations.some((name) => !/^\w+$/.test(name))) throw Error("Invalid AOT runtime table");
const runtimeDeclarations = ["AOTSchemaRuntimeOperations.h", "AOTRuntimeTable.h"]
  .map((file) => readFileSync(join(webkitDirectory(root), "include/JavaScriptCore", file), "utf8"))
  .join("\n");
const throwing = new Set(
  Array.from(runtimeDeclarations.matchAll(/JSC_DECLARE_JIT_OPERATION\(operationAOT(\w+),/g), (m) => m[1]),
);
if (!throwing.has("Throw") || throwing.has("Catch")) throw Error("Invalid AOT exception conventions");
const preserveMost = Array.from(
  runtimeDeclarations.matchAll(/AOT_PRESERVE_MOST_LEAF_ATTRIBUTES operationAOT(\w+)\(/g),
  (m) => m[1] ?? "",
);
if (!preserveMost.includes("StackStringBuilderAppendWide") || preserveMost.some((name) => !operations.includes(name)))
  throw Error("Invalid AOT leaf calling conventions");
const operationData = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/AOTOperationData.h"), "utf8");
const throwKinds = /enum class ThrowKind : uint8_t \{([^}]*)\}/.exec(operationData)?.[1]?.match(/\w+/g);
const throwSources = /enum class ThrowSiteSource : uint32_t \{([^}]*)\}/.exec(operationData)?.[1]?.match(/\w+/g);
if (!throwKinds?.length || !throwSources?.length) throw Error("Invalid AOT throw site table");
const sideTable = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/AOTSideTableCodes.h"), "utf8");
const sideBytes = /enum class SideTableByte : uint8_t \{([^}]*)\}/.exec(sideTable)?.[1]?.match(/\w+/g);
if (!sideBytes?.length || sideBytes.at(-1) !== "Continuation") throw Error("Invalid AOT side table format");
const include = (file: string) => readFileSync(join(webkitDirectory(root), "include/JavaScriptCore", file), "utf8");
const collecting = new Map<string, boolean>();
for (const group of include("AOTSchemaRuntimeOperationEffects.h").split("return;")) {
  const mayCollect = /sink\.(?:collects|unknownCode)\(\)/.test(group);
  for (const [, name] of group.matchAll(/case RuntimeOperation::(\w+):/g)) {
    if (!name || collecting.has(name)) throw Error("Invalid AOT operation effects");
    collecting.set(name, mayCollect);
  }
}
if (
  collecting.size !== operations.length ||
  operations.some((name) => !collecting.has(name)) ||
  preserveMost.some((name) => collecting.get(name)) ||
  !collecting.get("AllocateSlow") ||
  !collecting.get("Apply") ||
  collecting.get("PollAtPrologueWithoutCollecting") !== false
)
  throw Error("Invalid AOT collection conventions");
const stubDefinitions = Array.from(include("AOTStubFamilies.def").matchAll(/^#include "(\w+\.def)"/gm), (m) =>
  include(m[1] ?? ""),
).join("\n");
const stubFamilies = Array.from(stubDefinitions.matchAll(/^v\((\w+),/gm), (m) => m[1] ?? "");
const stubFrames = readFileSync(join(webkitDirectory(root), "include/JavaScriptCore/AOTStubFrames.h"), "utf8");
const frameKinds = /enum class StubFrameKind : uint8_t \{([^}]*)\}/.exec(stubFrames)?.[1]?.match(/\w+/g);
if (!frameKinds?.length || stubFamilies[0] !== "CallOperation") throw Error("Invalid AOT stub table");
// Entry expands these macros in declaration order after the schema operations.
const runtimeTable = include("AOTRuntimeTable.h");
for (const family of ["OPERATION_OUTSIDE_SCHEMA", "THUNK", "POINTER"]) {
  const block = runtimeTable.split("#define FOR_EACH_AOT_" + family + "(")[1]?.split(/\r?\n\r?\n/)[0];
  const names = Array.from(block?.matchAll(/^\s*(?:reserved|v)\((\w+)\)/gm) ?? [], (m) => m[1] ?? "");
  if (!names.length || block?.includes("FOR_EACH_AOT_")) throw Error("Review AOT runtime table family " + family);
  operations.push(...names.map((name) => name.replace(/^operation(?:AOT)?/, "")));
}
const rawOperations: string[] = [];
for (const [, file] of include("AOTStubFamilies.def").matchAll(/^#include "(AOT\w+Families\.def)"/gm)) {
  if (!file) throw Error("Missing stub definition file");
  for (const [, name] of include(file).matchAll(/^AOT_STUB_FRONT_END\((\w+),/gm)) {
    if (!name || !operations.includes(name)) throw Error("Unknown AOT stub operation in " + file);
    rawOperations.push(name);
  }
}
if (!rawOperations.length) throw Error("Missing AOT raw entries");
operations.push(...rawOperations.map((name) => "Raw" + name));
if (new Set(operations).size !== operations.length) throw Error("Duplicate AOT runtime operation");

const src = join(root, "crates/sk-mini-runtime/src");
const out = join(src, "aot/abi.rs");
const sources = readdirSync(src, { recursive: true, encoding: "utf8" })
  .filter((p) => p.endsWith(".rs") && join(src, p) !== out)
  .map((p) => readFileSync(join(src, p), "utf8"))
  .join("\n");

function constant(token: string): string {
  return token
    .replace(/Prototype(?=[A-Z])/g, "Proto")
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z])([A-Z][a-z])/g, "$1_$2")
    .toUpperCase();
}
function emit(namespace: string, tokens: readonly string[], type: string) {
  const names = new Set(
    Array.from(sources.matchAll(new RegExp("\\b" + namespace + "::([A-Z][A-Z_0-9]*)", "g")), (m) => m[1]),
  );
  const lines: string[] = [];
  // Keep the entire runtime operation table addressable when adding a new handler.
  const complete = [
    "op",
    "slot_kind",
    "runtime_error",
    "resume_mode",
    "suspended_iteration_kind",
    "call_site",
    "representation",
  ].includes(namespace);
  if (complete) lines.push("#[allow(dead_code)]");
  lines.push("pub(crate) mod " + namespace + " {");
  const used = new Set<string>();
  for (const [index, token] of tokens.entries()) {
    const name = constant(token);
    if (!complete && !names.has(name)) continue;
    if (used.has(name)) throw Error("Ambiguous AOT name " + name);
    used.add(name);
    lines.push("    pub const " + name + ": " + type + " = " + index + ";");
  }
  for (const name of names) if (!name || !used.has(name)) throw Error("Unknown AOT name " + name);
  lines.push("}");
  return lines.join("\n");
}
function builtinClasses(): string {
  const names = new Set<string>();
  for (const match of sources.matchAll(/#\[(?:skathi_macros::)?aot_class\(([\w,\s]+)\)\]/g)) {
    for (const name of match[1]?.split(",") ?? []) if (name.trim()) names.add(name.trim());
  }
  const lines = [
    "#[rustfmt::skip]",
    "#[allow(non_upper_case_globals)]",
    "pub(crate) mod builtin {",
    "    use crate::aot::entry::builtin::{Class, Method};",
  ];
  const tokens = new Map(rows.map((row) => [row.token, row]));
  function parent(token: string | null | undefined) {
    if (!token || token === "FunctionPrototype" || token === "ObjectPrototype") return "None";
    const row = tokens.get(token);
    if (!row) throw Error("Unknown AOT parent " + token);
    return "Some(" + row.id + ")";
  }
  for (const name of [...names].sort()) {
    const owner = tokens.get(name);
    if (!owner || !["Constructor", "Namespace"].includes(owner.kind)) throw Error("Unknown AOT class " + name);
    const proto = tokens.get(name + "Prototype");
    lines.push(
      "    pub(crate) const " + name + ": Class = Class {",
      "        id: " +
        owner.id +
        ", name: " +
        JSON.stringify(owner.name) +
        ", prototype: " +
        (proto ? "Some(" + proto.id + ")" : "None") +
        ",",
      "        global: " + (owner.holder === "GlobalThis") + ", constructor: " + (owner.kind === "Constructor") + ",",
      "        parent: " + parent(owner.inheritsFrom) + ", prototype_parent: " + parent(proto?.inheritsFrom) + ",",
      "        methods: &[",
    );
    for (const row of rows) {
      if (row.holder !== name && row.holder !== proto?.token) continue;
      if (row.kind === "Constructor" && row.holder === name) continue;
      const getter = row.kind === "Accessor";
      if (!getter && !["Method", "Function", "Constructor"].includes(row.kind)) continue;
      const symbol = row.symbol ? rows.find((s) => s.holder === "Symbol" && s.name === row.name) : undefined;
      const alias = row.sameObjectAs && tokens.get(row.sameObjectAs);
      if ((row.symbol && !symbol) || (row.sameObjectAs && !alias) || (row.kind === "Constructor" && alias !== owner))
        throw Error("Unknown AOT target for " + row.token);
      lines.push(
        "            Method::" +
          (getter ? "getter" : "new") +
          "(" +
          row.id +
          ", " +
          JSON.stringify(row.name) +
          ", " +
          (row.holder !== name) +
          ", " +
          (symbol ? "Some(" + symbol.id + ")" : "None") +
          ", " +
          (alias ? "Some(" + alias.id + ")" : "None") +
          "),",
      );
    }
    lines.push("        ],", "    };");
  }
  for (const kind of errorKinds) if (!names.has(kind)) throw Error("Missing AOT error class " + kind);
  lines.push(
    "    pub(crate) const ERROR_KINDS: &[u32] = &[" + errorKinds.map((name) => name + ".id").join(", ") + "];",
  );
  return [...lines, "}"].join("\n");
}

const operationFlags = (table: string, enabled: (name: string) => boolean) => [
  "#[rustfmt::skip]",
  "pub(crate) const " + table + ": [bool; " + operations.length + "] = [",
  ...Array.from({ length: Math.ceil(operations.length / 16) }, (_, index) => {
    const row = operations.slice(index * 16, (index + 1) * 16);
    return "    " + row.map((name) => enabled(name.replace(/^Raw/, ""))).join(", ") + ",";
  }),
  "];",
];

const result = [
  "// Generated by bun scripts/aot/mini-abi.ts. Do not edit.",
  "// table " + pin.table.id,
  "",
  'pub const FRONTEND_REVISION: &str = "' + pin.frontend.revision + '";',
  'pub const ENGINE_VERSION: &str = "' + pin.engine.revision + '";',
  'pub const BUILD_TABLE_ID: &str = "' + pin.table.id + '";',
  "",
  emit("js", entries, "u32"),
  "",
  builtinClasses(),
  "",
  hostTable(dump),
  "",
  emit("ty", tags, "u8"),
  "",
  emit("class", classes, "u32"),
  "#[rustfmt::skip]",
  "pub(crate) const CLASS_PARENTS: &[u16] = &[" + classParents.join(", ") + "];",
  "",
  emit("put_mode", declaredEnum("PutMode"), "u32"),
  "",
  emit("slot_kind", slotKinds, "u8"),
  "",
  emit("method_kind", declaredEnum("MethodKind"), "u32"),
  "",
  emit("global_step", declaredEnum("GlobalDeclarationStep"), "u32"),
  emit("module_kind", declaredEnum("ModuleKind"), "u8"),
  emit("export_kind", declaredEnum("ModuleExportKind"), "u8"),
  emit("require_result", declaredEnum("RequireResult"), "u8"),
  emit("slot_repr", declaredEnum("SlotRepresentation"), "u8"),
  "",
  emit("op", operations, "usize"),
  "",
  '#[cfg(all(unix, target_arch = "x86_64"))]',
  "#[rustfmt::skip]",
  "pub(crate) const fn preserve_most(slot: usize) -> bool {",
  "    matches!(slot,",
  ...preserveMost.map((name, i) => "        " + (i ? "| " : "") + "op::" + constant(name)),
  "    )",
  "}",
  "",
  "#[rustfmt::skip]",
  "pub(crate) const RAW_ENTRIES: &[(usize, usize)] = &[",
  ...rawOperations.map((name) => "    (op::RAW_" + constant(name) + ", op::" + constant(name) + "),"),
  "];",
  "",
  emit("opcode", opcodes, "u32"),
  emit("side_byte", sideBytes, "usize"),
  emit("throw_kind", throwKinds, "u32"),
  emit("throw_source", throwSources, "u32"),
  emit("stub_family", stubFamilies, "u64"),
  emit("stub_frame", frameKinds, "u8"),
  "",
  ...operationFlags("CAN_THROW", (name) => throwing.has(name)),
  "",
  ...operationFlags("CAN_COLLECT", (name) => collecting.get(name) === true),
  "",
  "pub(crate) const LINK_TIME_CONSTANTS: &[&str] = &[",
  ...linkTimeConstants.map((name) => "    " + JSON.stringify(name) + ","),
  "];",
  "",
  emit("runtime_error", declaredEnum("RuntimeErrorKind"), "u32"),
  emit("resume_mode", declaredEnum("ResumeMode"), "u32"),
  emit("suspended_iteration_kind", declaredEnum("SuspendedIterationKind"), "u32"),
  emit("call_site", declaredEnum("CallSiteKind"), "u8"),
  emit("representation", declaredEnum("Representation"), "u32"),
  emit("cell_test", declaredEnum("CellTestKind"), "u8"),
  "",
  "#[rustfmt::skip]",
  "pub(crate) const BOXED_METHODS: &[u32] = &[" + boxedIDs.join(", ") + "];",
  "",
  "#[rustfmt::skip]",
  "macro_rules! runtime_operations {",
  "    ($emit:ident) => { $emit! {",
  ...operations.map((name, id) => "        " + id + ' => "' + name + '",'),
  "    } };",
  "}",
  "pub(crate) use runtime_operations;",
  "",
  "macro_rules! operation_names {",
  "    ($($id:literal => $name:literal,)*) => { [$($name),*] };",
  "}",
  "pub(crate) const OPERATIONS: [&str; " + operations.length + "] = runtime_operations!(operation_names);",
  "",
].join("\n");
if (process.argv.includes("--check")) {
  if (readFileSync(out, "utf8").replaceAll("\r\n", "\n") !== result)
    throw Error("Run bun scripts/aot/mini-abi.ts to refresh the mini ABI");
} else writeFileSync(out, result);
