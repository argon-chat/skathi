// The tags the embedding program registers (Rust: `Builder::element`), as `sk types` lists them beside the app's entry.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { SFCDescriptor, SFCScriptBlock } from "vue/compiler-sfc";

export const NATIVE_ELEMENTS_FILE = "native-elements.json";

/** The listed tags; none without a list. */
export function nativeElements(srcDir: string): string[] {
  const path = join(srcDir, NATIVE_ELEMENTS_FILE);
  if (!existsSync(path)) return [];
  let tags: unknown;
  try {
    tags = JSON.parse(readFileSync(path, "utf8"));
  } catch {
    tags = null;
  }
  if (!Array.isArray(tags) || !tags.every((tag): tag is string => typeof tag === "string" && tag.includes("-")))
    throw new Error(`${path} is not a list of element names. Write it again: sk types --exe <program>`);
  return tags;
}

/** What Vue's compiler asks of a tag it does not know: is it an element of the host, not a component? */
export const customElementTest =
  (elements: readonly string[]) =>
  (tag: string): boolean =>
    tag === "lottie" || tag.startsWith("sk-") || elements.includes(tag);

const pascal = (tag: string) => tag.replace(/(?:^|-)(\w)/g, (_, c: string) => c.toUpperCase());

type Statement = NonNullable<SFCScriptBlock["scriptAst"]>[number];
type Expression = Extract<Statement, { type: "ExpressionStatement" }>["expression"];

const bare = (value: Expression): Expression =>
  value.type === "TSAsExpression" || value.type === "TSSatisfiesExpression" ? bare(value.expression) : value;

/** The names in the `components` option, where the script writes them out. */
function registeredComponents(script: readonly Statement[]): string[] {
  const values = new Map<string, Expression>();
  const options: Expression[] = [];
  for (const statement of script) {
    if (statement.type === "VariableDeclaration") {
      for (const { id, init } of statement.declarations)
        if (id.type === "Identifier" && init) values.set(id.name, init);
    } else if (statement.type === "ExportDefaultDeclaration") {
      const value = statement.declaration;
      if (
        value.type !== "FunctionDeclaration" &&
        value.type !== "ClassDeclaration" &&
        value.type !== "TSDeclareFunction"
      )
        options.push(value);
    } else if (statement.type === "ExpressionStatement") {
      const call = statement.expression;
      if (call.type === "CallExpression" && call.callee.type === "Identifier" && call.callee.name === "defineOptions")
        options.push(call);
    }
  }
  const objectOf = (written: Expression) => {
    let value = bare(written);
    if (value.type === "Identifier") value = bare(values.get(value.name) ?? value);
    // defineComponent({ … }) and the like.
    const last = value.type === "CallExpression" ? value.arguments.at(-1) : undefined;
    if (last && last.type !== "SpreadElement" && last.type !== "ArgumentPlaceholder") value = bare(last);
    return value.type === "ObjectExpression" ? value.properties : [];
  };
  const nameOf = (property: ReturnType<typeof objectOf>[number]) => {
    if (property.type === "SpreadElement" || property.computed) return undefined;
    if (property.key.type === "Identifier") return property.key.name;
    return property.key.type === "StringLiteral" ? property.key.value : undefined;
  };
  return options.flatMap(objectOf).flatMap((option) => {
    if (option.type !== "ObjectProperty" || nameOf(option) !== "components") return [];
    return objectOf(option.value as Expression).flatMap((component) => nameOf(component) ?? []);
  });
}

/** A template may not use the tag of an element where a component it can see answers to the same name. */
export function checkElementNames(
  descriptor: SFCDescriptor,
  compiled: Pick<SFCScriptBlock, "imports" | "scriptAst" | "scriptSetupAst">,
  elements: readonly string[],
  file: string,
): void {
  const root = descriptor.template?.ast;
  if (!elements.length || !root) return;
  const imports = Object.entries(compiled.imports ?? {});
  const components = new Set([
    ...imports.filter(([, own]) => !own.isType).map(([name]) => name),
    ...registeredComponents([...(compiled.scriptAst ?? []), ...(compiled.scriptSetupAst ?? [])]),
  ]);
  const clashes = new Map<string, string>();
  for (const tag of elements) {
    const name = pascal(tag);
    const own = [tag, name, name.charAt(0).toLowerCase() + name.slice(1)].find((n) => components.has(n));
    if (own) clashes.set(tag, own);
  }
  if (!clashes.size) return;
  type Node = { tag?: string; children?: unknown; loc: { start: { line: number; column: number } } };
  const open: Node[] = [root];
  for (let node = open.pop(); node; node = open.pop()) {
    const own = node.tag && clashes.get(node.tag);
    if (own) {
      const { line, column } = node.loc.start;
      throw new Error(
        `${file}:${line}:${column}: <${node.tag}> is an element of the program, and ${own} is a component here. ` +
          `Write <${pascal(node.tag!)}> for the component, or give it another name`,
      );
    }
    if (Array.isArray(node.children)) open.push(...(node.children as Node[]));
  }
}
