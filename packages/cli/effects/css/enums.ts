import { basename } from "node:path";
import { codeOf, readText, topLevel, withoutStrings } from "../common/text";
import type { EffectSource } from "../compile";
import type { DeclaredModule, Declaration } from "../gpu/reflection";
import { attr } from "../redslangc";
import { type EnumCase, REFLECT_PARAM, type Reflection, SchemaError } from "./schema";

function cssName(name: string): string {
  return name
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/([A-Z])([A-Z][a-z])/g, "$1-$2")
    .replace(/([a-zA-Z0-9])_+(?=[a-zA-Z0-9])/g, "$1-")
    .toLowerCase();
}

function caseNames(source: string, decl: Declaration, where: string): string[] {
  const code = withoutStrings(codeOf(source))
    .split("\n")
    .slice((decl.line ?? 1) - 1)
    .join("\n");
  const body = code.slice((decl.column ?? 1) - 1).match(/^[^{]*\{([^{}]*)\}/)?.[1];
  const names: string[] = [];
  const seen = new Set<string>();
  for (const item of topLevel(body ?? "")) {
    if (!item) continue;
    const name = /^([A-Za-z_]\w*)\s*(?:=|$)/.exec(item)?.[1];
    if (!name) throw new SchemaError(`${where}: declare each enum case as a name with an optional integer value`);
    const css = cssName(name);
    if (seen.has(css) || seen.has(name.toLowerCase())) {
      throw new SchemaError(`${where}: rename ${name} to give every enum case a distinct CSS spelling`);
    }
    seen.add(css);
    seen.add(name.toLowerCase());
    names.push(name);
  }
  if (!names.length) throw new SchemaError(`${where}: declare at least one case in ${decl.name}`);
  return names;
}

const fields = (r: Reflection | null) =>
  r?.parameters?.find((p) => p.name === REFLECT_PARAM)?.type?.elementType?.fields ?? [];

function enumDeclaration(modules: DeclaredModule[], type: string): Declaration | undefined {
  const path = type.split(".");
  const name = path.pop();
  let scope = modules.flatMap((m) => m.declarations);
  for (const part of path) {
    scope = scope.flatMap((d) =>
      d.name === part && (d.kind === "namespace" || d.kind === "struct") ? (d.children ?? []) : [],
    );
  }
  return scope.find((d) => d.kind === "enum" && d.name === name);
}

// Slang reflects an enum as its underlying scalar. Declarations retain the type and location,
// but omit cases. Read their names there and let Slang evaluate every initializer in one probe.
export async function reflectEnums(
  s: EffectSource,
  reflection: Reflection | null,
  modules: DeclaredModule[],
  library: readonly [string, string][],
  probe: (declaration: string) => Promise<Reflection | null>,
): Promise<void> {
  const main = modules.find((m) => m.file === s.sourceName);
  const members = main?.declarations.find((d) => d.kind === "struct" && d.name === s.struct)?.children;
  const values: string[] = [];
  const enums = new Map<string, EnumCase[]>();
  const pending: Array<{ item: EnumCase; unsigned: boolean; where: string }> = [];
  for (const field of fields(reflection)) {
    const scalar = field.type;
    if (scalar?.kind !== "scalar" || scalar.scalarType === "float32") continue;
    const type = members?.find((d) => d.kind === "variable" && d.name === field.name)?.type;
    if (!type) continue;
    const where = `${basename(s.file)}: \`${s.struct}.${String(field.name)}\``;
    let cases = enums.get(type);
    if (!cases) {
      const decl = enumDeclaration(modules, type);
      if (!decl?.file) continue;
      if (scalar.scalarType !== "int32" && scalar.scalarType !== "uint32") {
        throw new SchemaError(`${where}: use int or uint as the underlying type of ${type}`);
      }
      const file = library.find(([name]) => `${name.replaceAll(".", "/")}.slang` === decl.file)?.[1] ?? decl.file;
      const source = file === s.sourceName ? s.source : readText(file);
      cases = caseNames(source, decl, where).map((name) => {
        const item = { name, css: cssName(name), value: 0 };
        values.push(`[SkEnumValue(int(${type}.${name}))] float c${values.length};`);
        pending.push({ item, unsigned: scalar.scalarType === "uint32", where });
        return item;
      });
      enums.set(type, cases);
    }
    scalar.enumeration = { type, cases };
  }
  if (!pending.length) return;
  const reflected = fields(
    await probe(`[__AttributeUsage(_AttributeTargets.Var)]
struct SkEnumValueAttribute { int value; };
struct sk_EnumCases {
${values.join("\n")}
};`),
  );
  for (const [i, { item, unsigned, where }] of pending.entries()) {
    const raw = attr(reflected[i]?.userAttribs, "SkEnumValue")?.arguments[0];
    if (typeof raw !== "number") throw new SchemaError(`${where}: cannot read the value of ${item.name}`);
    item.value = unsigned ? raw >>> 0 : raw;
    if (Math.fround(item.value) !== item.value) {
      throw new SchemaError(`${where}: choose an integer for ${item.name} that fits exactly in a float slot`);
    }
  }
}
