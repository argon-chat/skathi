<script lang="ts">
  let selected = $state<number[]>([]);
  let moved = $state(0);
</script>

<node-graph
  class="graph"
  count={3}
  onselect={(event) => (selected = event.detail)}
  onmove={(event) => (moved = event.detail.dx)}
></node-graph>
<p class="selected">{selected.join(", ")}</p>
<p class="moved">{Math.round(moved)}</p>

<style>
  .graph {
    display: block;
    width: 400px;
    height: 300px;
    background: #17191d;
    color: white;
  }
</style>
