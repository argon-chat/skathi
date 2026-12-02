import type { Component, Snippet } from "svelte";
import type { HTMLAttributes } from "svelte/elements";
import type { SkMenuAppearance } from "../context-menu";

declare const SkSubmenu: Component<
  HTMLAttributes<HTMLDivElement> & SkMenuAppearance & { label: string; disabled?: boolean; children?: Snippet }
>;
export default SkSubmenu;
