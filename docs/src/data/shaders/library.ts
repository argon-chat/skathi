import { declarations, signatureOf, type Declaration } from "./declarations";
import { supported, type Category, type Guide, type ShaderEntry } from "./shared";

// Exported for the generated entry point, outside the effect author's contract.
const wrapperSymbols = new Set([
  "SkEffectQuad",
  "sk_begin",
  "sk_finish",
  "sk_texture",
  "sk_content_mask_coverage",
  "sk_clamp_premultiplied",
]);

export function libraryEntries(files: Record<string, string>, guides: readonly Guide[]): ShaderEntry[] {
  const modules = Object.entries(files).map(([file, source]) => {
    const modulePath = file.split("packages/cli/effects/").at(-1)!;
    return { module: modulePath.replace(/\.slang$/, "").replaceAll("/", "."), path: modulePath, source };
  });
  // A module another one re-exports is documented with the module users import; `sk.attributes`,
  // which both `sk` and `sk.gpu` re-export, with `sk`.
  const owner = new Map<string, string>();
  for (const { module, source } of modules) {
    for (const m of source.matchAll(/^__exported import ([\w.]+);/gm)) {
      const held = owner.get(m[1]!);
      if (held === undefined || module.length < held.length) owner.set(m[1]!, module);
    }
  }
  const groups = new Map<string, typeof modules>();
  for (const m of modules) {
    const category = owner.get(m.module) ?? m.module;
    groups.set(category, [...(groups.get(category) ?? []), m]);
  }
  const entries: ShaderEntry[] = [];
  for (const [module, members] of groups) {
    const category = module as Category;
    const ownPath = `packages/cli/effects/${members.find((m) => m.module === module)?.path ?? members[0]!.path}`;
    const symbols = new Map<string, Declaration[]>();
    const sources = new Map<string, string>();
    const publicNames = new Set<string>();
    function collect(nodes: Declaration[], sourcePath: string, prefix = "", standalone = true) {
      for (const node of nodes) {
        if (category === "sk" && !prefix && (wrapperSymbols.has(node.name) || node.name.startsWith("SK_FLAG_")))
          continue;
        const name = prefix + node.name;
        const overloads = symbols.get(name) ?? [];
        overloads.push(node);
        symbols.set(name, overloads);
        if (!sources.has(name)) sources.set(name, sourcePath);
        if (standalone && node.kind !== "namespace") publicNames.add(name);
        collect(node.members, sourcePath, name + ".", node.kind === "namespace");
      }
    }
    for (const m of members) collect(declarations(m.source), `packages/cli/effects/${m.path}`);
    const sourceOf = (name: string) => sources.get(name) ?? ownPath;

    const moduleGuides = guides.filter((guide) => guide.category === category);
    const documented = new Set(
      moduleGuides
        .flatMap((guide) => [guide.name, ...(guide.aliases ?? [])])
        .flatMap((name) => symbols.get(name) ?? []),
    );
    function syntax(names: string[]) {
      const blocks: string[] = [];
      let previousScope = "";
      for (const name of names) {
        const scope = name.slice(0, Math.max(0, name.lastIndexOf(".")));
        if (scope && names.includes(scope)) continue;
        if (scope && scope !== previousScope) blocks.push(`// ${scope}`);
        previousScope = scope;
        const matches = symbols.get(name)!;
        for (const decl of matches) {
          const showDoc = (node: Declaration) =>
            node === decl ? names.length > 1 || matches.length > 1 : node.kind === "field" || !documented.has(node);
          blocks.push(signatureOf(decl, showDoc));
        }
      }
      return `import ${category};\n\n${blocks.join("\n")}`;
    }
    const claimed = new Set<string>();
    for (const guide of moduleGuides) {
      const primary = symbols.get(guide.name)?.[0];
      if (!primary) throw new Error(`${ownPath}: missing declaration for /shaders/${guide.slug}/ (${guide.name})`);
      // Search aliases may also be CSS spellings.
      const names = [guide.name, ...(guide.aliases ?? [])].filter((name) => symbols.has(name));
      for (const name of names) claimed.add(name);
      entries.push({
        ...guide,
        kind: primary.kind,
        summary: guide.summary ?? primary.summary,
        syntax: syntax(names),
        source: sourceOf(guide.name),
      });
    }
    for (const name of publicNames) {
      if (claimed.has(name)) continue;
      const overloads = symbols.get(name)!;
      const first = overloads[0]!;
      entries.push({
        ...supported,
        slug: `${category}.${name}`
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/-$/, ""),
        name,
        kind: first.kind,
        category,
        source: sourceOf(name),
        summary: first.summary || `Exported ${first.kind} in \`${category}\`.`,
        syntax: syntax([name]),
      });
    }
  }
  for (const guide of guides) {
    if (!entries.some((entry) => entry.slug === guide.slug))
      throw new Error(`Missing shader module for ${guide.category}.${guide.name}`);
  }
  if (new Set(entries.map((entry) => entry.slug)).size !== entries.length)
    throw new Error("Duplicate shader reference URL");
  return entries;
}
