<script setup lang="ts">
import { computed, ref } from "vue";

const songs = ref([
  { title: "Night train", likes: 98 },
  { title: "Paper boats", likes: 97 },
  { title: "Low tide", likes: 95 },
]);
const ranked = computed(() => [...songs.value].sort((a, b) => b.likes - a.likes));
</script>

<template>
  <ol>
    <li v-for="song in ranked" :key="song.title" class="song">
      {{ song.title }}
      <button @click="song.likes++">
        <span class="likes">{{ song.likes }}</span>
      </button>
    </li>
  </ol>
</template>

<style scoped>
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
