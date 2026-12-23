<script lang="ts">
  let songs = $state([
    { title: "Night train", likes: 98 },
    { title: "Paper boats", likes: 97 },
    { title: "Low tide", likes: 95 },
  ]);
  const ranked = $derived([...songs].sort((a, b) => b.likes - a.likes));
</script>

<ol>
  {#each ranked as song (song.title)}
    <li class="song">
      {song.title}
      <button onclick={() => song.likes++}>
        <span class="likes">{song.likes}</span>
      </button>
    </li>
  {/each}
</ol>

<style>
  /* #region css */
  .song {
    layout-transition: 400ms spring(0.2);
  }
  .likes {
    font-variant-numeric: tabular-nums;
    text-transition: numeric 300ms ease-out;
  }
  /* #endregion css */
  .song {
    display: flex;
    justify-content: space-between;
    width: 260px;
    padding: 8px;
  }
</style>
