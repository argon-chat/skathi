// The tags the embedding program registers (Rust: `Builder::element`), as `sk types` lists them beside the app's entry.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { BindingMetadata, SFCDescriptor } from "vue/compiler-sfc";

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

/** A template may not use the tag of an element where a component it imports answers to the same name. */
export function checkElementNames(
  descriptor: SFCDescriptor,
  bindings: BindingMetadata | undefined,
  elements: readonly string[],
  file: string,
): void {
  const root = descriptor.template?.ast;
  if (!elements.length || !bindings || !root) return;
  const clashes = new Map<string, string>();
  for (const tag of elements) {
    const name = pascal(tag);
    const own = [name, name.charAt(0).toLowerCase() + name.slice(1)].find((n) => bindings[n]?.startsWith("setup-"));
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
          `Write <${pascal(node.tag!)}> for the component, or import it under another name`,
      );
    }
    if (Array.isArray(node.children)) open.push(...(node.children as Node[]));
  }
}
