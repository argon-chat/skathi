<script lang="ts">
  import "./page.css";

  let rows = $state(["a", "b", "c", "d", "e"]);
  Object.assign(globalThis, { setRows: (next: string[]) => (rows = next) });
</script>

<div class="page">
  <div class="list">
    {#each rows as row (row)}
      <div id={`row-${row}`} class="row">{row}</div>
    {/each}
  </div>
</div>
