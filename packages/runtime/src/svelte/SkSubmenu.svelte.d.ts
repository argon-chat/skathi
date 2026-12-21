import type { Component, Snippet } from "svelte";
import type { HTMLAttributes } from "svelte/elements";
import type { SkMenuAppearance, SkMenuCloseReason, SkSubmenuHandle } from "../context-menu";

declare const SkSubmenu: Component<
  Omit<HTMLAttributes<HTMLDivElement>, "onclose"> &
    SkMenuAppearance & {
      label: string;
      disabled?: boolean;
      children?: Snippet;
      onopen?: () => void;
      onclose?: (reason: SkMenuCloseReason) => void;
    },
  SkSubmenuHandle
>;
export default SkSubmenu;
