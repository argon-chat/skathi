import type { Component, Snippet } from "svelte";
import type { HTMLAttributes } from "svelte/elements";
import type {
  SkContextMenuHandle,
  SkMenuAim,
  SkMenuCloseReason,
  SkMenuAppearance,
  SkMenuPlacement,
} from "../context-menu";

type Props<T> = Omit<HTMLAttributes<HTMLDivElement>, "children" | "onclose"> &
  SkMenuAppearance & {
    placement?: SkMenuPlacement;
    debugAim?: boolean;
    aim?: SkMenuAim;
    onclose?: (reason: SkMenuCloseReason) => void;
    children?: Snippet<[{ context: T | undefined }]>;
  };
type Menu<T> = Component<Props<T>, SkContextMenuHandle<T>>;
declare const SkContextMenu: <T = unknown>(...args: Parameters<Menu<T>>) => ReturnType<Menu<T>>;
export default SkContextMenu;
