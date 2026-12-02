<script lang="ts">
  import {
    SkWindow,
    defineKeymap,
    SkContextMenu,
    SkKbd,
    SkMenuItem,
    SkMenuSeparator,
    SkSubmenu,
    type SkContextMenuHandle,
  } from "@skathi-native/runtime/svelte";
  import { onMount } from "svelte";
  let menu: SkContextMenuHandle<string> | undefined = $state();
  const files = ["Notes.txt", "Draft.txt"];
  let last = $state("");
  const shortcut = defineKeymap({ keys: "Control+KeyQ" });
  onMount(() =>
    shortcut.bind(() => {
      last = "Shortcut fired";
    }),
  );
  onMount(() =>
    shortcut.on("up", (event) => {
      if (event.cancelled) last = "Shortcut cancelled";
    }),
  );
  let extra = $state(false);
  let debugAim = $state(false);
  let detached = $state(false);
  let controls = $state(false);
  let speed = $state(2);
  let menuBackdrop = $state<"acrylic" | "transparent">("acrylic");
  let placement = $state<"above" | "below">("below");
  Object.assign(globalThis, {
    openMenuAt: (x: number, y: number) => menu?.open({ x, y }, "Point"),
    setMenuControls: (value: boolean) => {
      if (value) speed = 2;
      controls = value;
    },
    setMenuBackdrop: (value: "acrylic" | "transparent") => (menuBackdrop = value),
    setMenuPlacement: (value: "above" | "below") => (placement = value),
    showMenuAim: (value: boolean) => (debugAim = value),
    setExtraMenuItem: (value: boolean) => (extra = value),
    showDetached: (value: boolean) => (detached = value),
    closeMenu: () => menu?.close(),
  });
</script>

<main class="files">
  {#each files as file (file)}
    <button oncontextmenu={(e) => menu?.open(e, file)} onclick={(e) => menu?.open(e.currentTarget, file)}>{file}</button
    >
  {/each}
  <output>{last}</output>
  <SkKbd id="layout-shortcut" map={shortcut} />
</main>
{#if detached}
  <SkWindow title="Detached files" bounds={{ width: 250, height: 140 }}>
    <button id="detached-trigger" onclick={(e) => menu?.open(e.currentTarget, "Detached.txt")}>Detached.txt</button>
  </SkWindow>
{/if}
<SkContextMenu bind:this={menu} aria-label="File actions" backdrop={menuBackdrop} {placement} {debugAim}>
  {#snippet children({ context: file })}
    <SkMenuItem onselect={() => (last = "Opened " + file)}>Open</SkMenuItem>
    {#if controls}
      <div id="speed-row" data-sk-menu-row>
        <input id="menu-speed" type="range" min="1" max="4" bind:value={speed} />
      </div>
    {/if}
    <SkMenuItem disabled>Rename <SkKbd keys="F2" variant="plain" /></SkMenuItem>
    {#if extra}
      <SkMenuItem>
        Open in a separate application window
        <SkKbd keys={{ alternatives: [{ mouse: "middle" }, { gamepad: "south" }] }} gamepadLayout="playstation" />
      </SkMenuItem>
    {/if}
    <SkMenuSeparator />
    <SkSubmenu label="Copy">
      <SkMenuItem onselect={() => (last = "Copied " + file)}>File name</SkMenuItem>
      <SkMenuItem>File path</SkMenuItem>
      <SkMenuItem>Folder name</SkMenuItem>
    </SkSubmenu>
    <SkSubmenu label="Move">
      <SkMenuItem onselect={() => (last = "Archived " + file)}>Archive</SkMenuItem>
    </SkSubmenu>
  {/snippet}
</SkContextMenu>

<style>
  .files {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    padding: 16px;
  }
</style>
