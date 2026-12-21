<script lang="ts">
  import {
    SkContextMenu,
    SkMenuItem,
    SkSubmenu,
    SkWindow,
    type SkContextMenuHandle,
    type SkSubmenuHandle,
  } from "@skathi-native/runtime/svelte";
  import Levels from "./Levels.svelte";

  const events: string[] = [];
  let shown = $state(true);
  let detached = $state(false);
  let last = $state("");
  let locked = $state(false);
  let levels = $state<Levels>();
  let menu = $state<SkContextMenuHandle>();
  let submenu = $state<SkSubmenuHandle>();
  Object.assign(globalThis, {
    takeEvents: () => events.splice(0).join(", "),
    openTop: (x: number, y: number, context: string) => levels?.openTop(x, y, context),
    openTopWithSpeed: () => levels?.openTopWithSpeed(),
    openAll: (selector: string) => {
      const owner = document.querySelector(selector);
      if (owner) void levels?.openAll(owner);
    },
    showDetached: (value: boolean) => (detached = value),
    levelState: () => levels?.levelState(),
    showLevels: (value: boolean) => (shown = value),
    openMenu: () => menu?.open({ x: 12, y: 40 }),
    closeMenu: () => menu?.close(),
    openSubmenu: (keyboard: boolean) => submenu?.open({ keyboard }),
    closeSubmenu: () => submenu?.close(),
    lockSubmenu: (value: boolean) => (locked = value),
  });
</script>

<output>{last}</output>
{#if shown}
  <Levels bind:this={levels} {events} onselect={(text) => (last = text)} />
{/if}
{#if detached}
  <SkWindow title="Detached" bounds={{ width: 250, height: 140 }}>
    <div id="detached">Detached</div>
  </SkWindow>
{/if}
<SkContextMenu bind:this={menu} aria-label="File" onclose={(reason) => events.push("menu " + reason)}>
  <SkMenuItem>Open</SkMenuItem>
  <SkSubmenu
    bind:this={submenu}
    label="Copy"
    disabled={locked}
    onopen={() => events.push("copy open")}
    onclose={(reason) => events.push("copy " + reason)}
  >
    <SkMenuItem>Name</SkMenuItem>
  </SkSubmenu>
</SkContextMenu>
