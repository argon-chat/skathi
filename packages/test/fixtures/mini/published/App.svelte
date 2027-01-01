<script lang="ts">
  import { onMount } from "svelte";
  import { probe } from "./probe";

  let rows = $state(["amber", "green", "blue"]);
  const pairs = $derived(rows.length * 7);
  onMount(() => probe("swatches", pairs));
</script>

<main>
  {#each rows as color}
    <p>{color}</p>
  {/each}
</main>
