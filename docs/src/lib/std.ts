import { categories, categoryNotes, entries, workerSupport as modules } from "../data/std/entries";
import type { Category, Module } from "../data/std/shared";
import type { Reference } from "./reference";
import { bindings } from "../../scripts/bindings-reference";
import { rustBinding } from "../../scripts/rust-bindings";
import { apiEntries } from "./api-entries";

const api = bindings();
export const moduleOverview = [...api.moduleSummaries];

/** Whether a worker can import `module`, and what differs there; undefined for a module without entries. */
export const workerSupport = (module: string): Module | undefined => modules.get(module as Category);

export const stdReference: Reference = {
  id: "std",
  title: "Skathi modules",
  noun: "classes, namespaces, functions",
  worker: workerSupport,
  categories,
  categoryNotes,
  entries: categories.flatMap((category) => {
    const scope = api.std.get(category)!;
    const guides = entries
      .filter((entry) => entry.category === category)
      .map((entry) => {
        const names = Array.isArray(entry.declaration) ? entry.declaration : [entry.name];
        const root = names[0]!.replace(/\(\)$/, "").split(".")[0]!;
        const symbol = scope.get(root);
        const nativeBinding =
          symbol && (rustBinding(entry.category, root) ?? rustBinding(entry.category, api.typeName(symbol) ?? root));
        const source = symbol && api.describe(symbol).source;
        const provenance = { ...(source && { source }), ...(nativeBinding && { nativeBinding }) };
        if (entry.link || (!entry.declaration && entry.syntax)) return { ...entry, ...provenance };
        const lines = names.map((name) => api.syntax(scope, name, true));
        if (lines.includes(undefined)) {
          if (entry.declaration)
            throw new Error(`Missing public declaration for ${entry.category} / ${names.join(", ")}`);
          return { ...entry, ...provenance };
        }
        const imported = [...new Set(names.map((name) => name.replace(/\(\)$/, "").split(".")[0]!))];
        const imports = imported.map((name) => (api.typeOnly(scope.get(name)!) ? `type ${name}` : name));
        const syntax = `import { ${imports.join(", ")} } from "${entry.category}";\n\n${lines.join("\n\n")}`;
        return { ...entry, ...provenance, syntax };
      });
    return apiEntries(category, scope, guides);
  }),
  source: "docs/src/data/std/entries.ts",
};
