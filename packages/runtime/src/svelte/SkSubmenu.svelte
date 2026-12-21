<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import {
    bindSubmenuTrigger,
    createMenuLevel,
    type SkMenuAppearance,
    type SkMenuCloseReason,
  } from "@skathi-native/runtime";
  let {
    label,
    disabled = false,
    backdrop,
    corner,
    shadow,
    children,
    onopen,
    onclose,
    class: className,
    ...attrs
  }: Omit<HTMLAttributes<HTMLDivElement>, "onclose"> &
    SkMenuAppearance & {
      label: string;
      disabled?: boolean;
      onopen?: () => void;
      onclose?: (reason: SkMenuCloseReason) => void;
      children?: Snippet;
    } = $props();
  let visible = $state(false);
  let row: HTMLElement | undefined;
  const menu = createMenuLevel({
    appearance: () => ({ backdrop, corner, shadow }),
    onopen() {
      visible = true;
      onopen?.();
    },
    onclose(reason) {
      visible = false;
      onclose?.(reason);
    },
  });

  export function open(options?: { keyboard?: boolean }) {
    if (row && !disabled) menu.openSubmenu(row, options);
  }
  export function close() {
    menu.close();
  }
  $effect(menu.refresh);
  onDestroy(close);
  function trigger(el: HTMLElement) {
    row = el;
    const unbind = bindSubmenuTrigger(el, open);
    return () => {
      unbind();
      row = undefined;
    };
  }
  function panel(el: HTMLElement) {
    menu.attach(el);
    return () => menu.attach(null);
  }
</script>

<!-- svelte-ignore a11y_interactive_supports_focus a11y_click_events_have_key_events -->
<div
  {...attrs}
  class={["sk-menu-item", className]}
  role="menuitem"
  aria-haspopup="menu"
  aria-expanded={visible}
  aria-disabled={disabled}
  {@attach trigger}
  onclick={() => open()}
>
  <span>{label}</span><span aria-hidden="true" class="sk-menu-arrow"></span>
</div>
{#if visible}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div
    class="sk-context-menu"
    data-sk-menu-popup=""
    role="menu"
    aria-label={label}
    {@attach panel}
    onmousedown={(event) => event.preventDefault()}
  >
    {@render children?.()}
  </div>
{/if}
