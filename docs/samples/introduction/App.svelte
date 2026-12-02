<script lang="ts">
  let count = $state(0);
</script>

<main class="window">
  <h1>A little more native.</h1>
  <button onclick={() => count++}>Clicked {count} times</button>
</main>

<style>
  .window {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 16px;
    height: 100%;
  }
</style>
