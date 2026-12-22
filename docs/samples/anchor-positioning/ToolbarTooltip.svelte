<script lang="ts">
  const tools = [
    { icon: "↶", label: "Undo" },
    { icon: "↷", label: "Redo" },
    { icon: "⌕", label: "Find in this document" },
  ];
  let label = $state("");
</script>

<div class="toolbar">
  {#each tools as tool (tool.label)}
    <button aria-label={tool.label} onmouseenter={() => (label = tool.label)} onmouseleave={() => (label = "")}>
      {tool.icon}
    </button>
  {/each}
</div>
{#if label}
  <div class="tooltip" role="tooltip">{label}</div>
{/if}

<style>
  /* #region css */
  .toolbar button:hover {
    anchor-name: --hovered;
  }
  .tooltip {
    position: fixed;
    position-anchor: --hovered;
    position-area: bottom;
    position-try-fallbacks: flip-block;
    margin-top: 6px;
    pointer-events: none;
  }
  /* #endregion css */
  .toolbar {
    display: flex;
    gap: 4px;
  }
  .tooltip {
    padding: 4px 8px;
    border-radius: 6px;
    background: #2a2a2e;
  }
</style>
