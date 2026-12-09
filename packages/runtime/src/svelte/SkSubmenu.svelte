<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import { contextMenuRenderer, type SkMenuAppearance, type SkMenuCloseReason } from "@skathi-native/runtime";
  const { createContextMenu, bindSubmenu } = contextMenuRenderer;
  let {
    label,
    disabled = false,
    backdrop,
    corner,
    shadow,
    children,
    onclose,
    class: className,
    ...attrs
  }: Omit<HTMLAttributes<HTMLDivElement>, "onclose"> &
    SkMenuAppearance & {
      label: string;
      disabled?: boolean;
      onclose?: (reason: SkMenuCloseReason) => void;

      children?: Snippet;
    } = $props();
  let visible = $state(false);
  const menu = createContextMenu(
    () => ({ backdrop, corner, shadow }),
    (value, _data, reason) => {
      visible = value;
      if (!value && reason) onclose?.(reason);
    },
  );
  $effect(menu.refreshAppearance);
  onDestroy(menu.close);
  function trigger(el: HTMLElement) {
    return bindSubmenu(el, (keyboard) => {
      if (!disabled) menu.openSubmenu(el, keyboard);
    });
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
  onclick={(event) => {
    if (!disabled) menu.openSubmenu(event.currentTarget, false);
  }}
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
