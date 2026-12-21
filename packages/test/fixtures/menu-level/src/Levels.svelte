<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import { bindSubmenuTrigger, createMenuLevel, selectMenuItem } from "@skathi-native/runtime/svelte";

  let { events, onselect }: { events: string[]; onselect: (text: string) => void } = $props();
  let file = $state<string>();
  let topOpen = $state(false);
  let speedOpen = $state(false);
  let fineOpen = $state(false);
  let trigger: HTMLElement | undefined;
  let fineTrigger = $state<HTMLElement>();
  const top = createMenuLevel<string>({
    appearance: () => ({ backdrop: "none" }),
    aim: () => "motion",
    onopen(context) {
      topOpen = true;
      file = context;
      events.push("top open " + context);
    },
    onclose(reason) {
      topOpen = false;
      events.push("top " + reason);
    },
  });
  const speed = createMenuLevel({
    onopen() {
      speedOpen = true;
      events.push("speed open");
    },
    onclose(reason) {
      speedOpen = false;
      events.push("speed " + reason);
    },
  });
  const fine = createMenuLevel({
    onopen: () => (fineOpen = true),
    onclose: () => (fineOpen = false),
  });
  const root = (level: { attach(el: HTMLElement | null): void }) => (el: HTMLElement) => {
    level.attach(el);
    return () => level.attach(null);
  };
  function speedTrigger(el: HTMLElement) {
    trigger = el;
    return bindSubmenuTrigger(el, (options) => speed.openSubmenu(el, options));
  }
  onDestroy(top.close);

  export const openTop = (x: number, y: number, context: string) => top.open({ x, y }, context);
  export async function openTopWithSpeed() {
    top.open({ x: 12, y: 40 }, "Keyboard");
    await tick();
    if (trigger) speed.openSubmenu(trigger, { keyboard: true });
  }
  export async function openAll(owner: Element) {
    top.open({ x: 12, y: 40, owner }, "All");
    await tick();
    if (trigger) speed.openSubmenu(trigger);
    await tick();
    if (fineTrigger) fine.openSubmenu(fineTrigger);
  }
  export const levelState = () => [top.isOpen, speed.isOpen].join();
</script>

{#if topOpen}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="panel" role="menu" aria-label="Playback" {@attach root(top)} onmousedown={(e) => e.preventDefault()}>
    <button class="row" role="menuitem" onclick={(e) => selectMenuItem(e, false, () => onselect("Played " + file))}>
      Play
    </button>
    <button
      class="row"
      role="menuitem"
      aria-haspopup="menu"
      aria-expanded={speedOpen}
      {@attach speedTrigger}
      onclick={(e) => speed.openSubmenu(e.currentTarget, { keyboard: e.detail === 0 })}>Speed</button
    >
  </div>
{/if}
{#if speedOpen}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="panel" role="menu" aria-label="Speed" {@attach root(speed)} onmousedown={(e) => e.preventDefault()}>
    <button class="row" role="menuitem" onclick={() => speed.close()}>Done</button>
    <button class="row" role="menuitem" onclick={(e) => selectMenuItem(e, false, () => onselect("Faster"))}
      >Faster</button
    >
    <button bind:this={fineTrigger} class="row" role="menuitem" aria-haspopup="menu">Fine</button>
  </div>
{/if}
{#if fineOpen}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="panel" role="menu" aria-label="Fine" {@attach root(fine)} onmousedown={(e) => e.preventDefault()}>
    <button class="row" role="menuitem">Slower</button>
  </div>
{/if}

<style>
  .panel {
    min-width: 140px;
    padding: 4px;
    background: #fff;
    color: #111;
  }
  .row {
    display: block;
    width: 100%;
    height: 24px;
    text-align: left;
  }
  :global(.row[data-active]) {
    background: #cde;
  }
</style>
