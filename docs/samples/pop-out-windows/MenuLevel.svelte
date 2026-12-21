<script lang="ts">
  import { bindSubmenuTrigger, createMenuLevel, selectMenuItem, type SkMenuLevel } from "@skathi-native/runtime/svelte";
  import { onDestroy } from "svelte";

  let file = $state<string>();
  let speed = $state(1);
  let topOpen = $state(false);
  let speedOpen = $state(false);

  const top = createMenuLevel<string>({
    onopen(context) {
      file = context;
      topOpen = true;
    },
    onclose: () => (topOpen = false),
  });
  const speeds = createMenuLevel({
    onopen: () => (speedOpen = true),
    onclose: () => (speedOpen = false),
  });

  function root<T>(level: SkMenuLevel<T>) {
    return (el: HTMLElement) => {
      level.attach(el);
      return () => level.attach(null);
    };
  }
  const trigger = (row: HTMLElement) => bindSubmenuTrigger(row, (options) => speeds.openSubmenu(row, options));
  onDestroy(top.close);
</script>

<button oncontextmenu={(e) => top.open(e, "Holiday.mp4")}>Holiday.mp4 at {speed}×</button>

{#if topOpen}
  <div
    class="panel"
    role="menu"
    tabindex="-1"
    aria-label={file}
    {@attach root(top)}
    onmousedown={(e) => e.preventDefault()}
  >
    <button class="row" role="menuitem" onclick={(e) => selectMenuItem(e, false, () => (speed = 1))}
      >Normal speed</button
    >
    <button
      class="row"
      role="menuitem"
      aria-haspopup="menu"
      aria-expanded={speedOpen}
      {@attach trigger}
      onclick={(e) => speeds.openSubmenu(e.currentTarget)}
    >
      Speed <span>{speed}×</span>
    </button>
  </div>
{/if}

{#if speedOpen}
  <div
    class="panel"
    role="menu"
    tabindex="-1"
    aria-label="Speed"
    {@attach root(speeds)}
    onmousedown={(e) => e.preventDefault()}
  >
    {#each [1, 1.5, 2] as n (n)}
      <button class="row" role="menuitemradio" aria-checked={n === speed} onclick={() => (speed = n)}>{n}×</button>
    {/each}
    <button class="row" role="menuitem" onclick={() => speeds.close()}>Done</button>
  </div>
{/if}

<style>
  .panel {
    min-width: 180px;
    padding: 4px;
    background: Canvas;
    color: CanvasText;
  }
  .row {
    display: flex;
    justify-content: space-between;
    width: 100%;
    padding: 6px 10px;
  }
  .row:global([data-active]),
  .row[aria-checked="true"] {
    background: Highlight;
    color: HighlightText;
  }
</style>
