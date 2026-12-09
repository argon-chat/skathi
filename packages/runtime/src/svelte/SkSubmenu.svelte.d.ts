import type { Component, Snippet } from "svelte";
import type { HTMLAttributes } from "svelte/elements";
import type { SkMenuAppearance, SkMenuCloseReason } from "../context-menu";

declare const SkSubmenu: Component<
  Omit<HTMLAttributes<HTMLDivElement>, "onclose"> &
    SkMenuAppearance & {
      label: string;
      disabled?: boolean;
      children?: Snippet;
      onclose?: (reason: SkMenuCloseReason) => void;
    }
>;
export default SkSubmenu;
