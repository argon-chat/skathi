<script lang="ts" generics="T = unknown">
  import { onDestroy, type Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import {
    createMenuLevel,
    type SkMenuAim,
    type SkMenuCloseReason,
    type SkMenuAnchor,
    type SkMenuAppearance,
    type SkMenuPlacement,
  } from "@skathi-native/runtime";

  let {
    backdrop,
    corner,
    shadow,
    placement,
    debugAim = false,
    aim,
    onclose,
    children,
    class: className,
    ...attrs
  }: Omit<HTMLAttributes<HTMLDivElement>, "children" | "onclose"> &
    SkMenuAppearance & {
      placement?: SkMenuPlacement;
      debugAim?: boolean;
      aim?: SkMenuAim;
      onclose?: (reason: SkMenuCloseReason) => void;
      children?: Snippet<[{ context: T | undefined }]>;
    } = $props();
  let visible = $state(false);
  let context = $state.raw<T | undefined>();
  const menu = createMenuLevel<T>({
    appearance: () => ({ backdrop, corner, shadow }),
    placement: () => placement,
    aim: () => aim,
    debugAim: () => debugAim,
    onopen(data) {
      visible = true;
      context = data;
    },
    onclose(reason) {
      visible = false;
      context = undefined;
      onclose?.(reason);
    },
  });

  export function open(anchor: SkMenuAnchor, context?: T) {
    menu.open(anchor, context);
  }
  export function close() {
    menu.close();
  }
  $effect(menu.refresh);
  onDestroy(close);
  function attach(el: HTMLElement) {
    menu.attach(el);
    return () => menu.attach(null);
  }
</script>

{#if visible}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div
    {...attrs}
    class={["sk-context-menu", className]}
    data-sk-menu-popup=""
    role="menu"
    {@attach attach}
    onmousedown={(event) => event.preventDefault()}
  >
    {@render children?.({ context })}
  </div>
{/if}
