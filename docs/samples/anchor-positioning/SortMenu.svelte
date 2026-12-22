<script lang="ts">
  const orders = ["Name", "Date changed", "Size"];
  let order = $state(orders[0]);
  let open = $state(false);

  function choose(name: string) {
    order = name;
    open = false;
  }
</script>

<div class="sort">
  <button class="trigger" onclick={() => (open = !open)}>Sort: {order}</button>
  {#if open}
    <div class="menu" role="menu">
      {#each orders as name (name)}
        <button role="menuitem" onclick={() => choose(name)}>{name}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  /* #region css */
  .sort {
    anchor-scope: --trigger;
  }
  .trigger {
    anchor-name: --trigger;
  }
  .menu {
    position: fixed;
    position-anchor: --trigger;
    position-area: bottom span-right;
    position-try-fallbacks:
      flip-block,
      flip-inline,
      flip-block flip-inline;
    min-width: anchor-size(width);
  }
  /* #endregion css */
  .menu {
    display: flex;
    flex-direction: column;
    padding: 4px;
    border-radius: 8px;
    background: #2a2a2e;
  }
</style>
