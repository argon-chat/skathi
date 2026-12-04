<script lang="ts">
  let title: string = $state("Ελληνικά — 日本語");
  let clicks = $state(0);

  function boom(times: number): void {
    clicks = times + title.length;
    if (clicks > 1000) return;
    throw new Error("sk-map-svelte-token " + clicks);
  }
</script>

<button onclick={() => boom(clicks)}>{title}</button>
