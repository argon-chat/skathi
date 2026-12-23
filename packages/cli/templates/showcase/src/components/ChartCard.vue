<script setup lang="ts">
import { computed, ref } from "vue";
import Card from "./Card.vue";

const songs = [
  { title: "Night Train", plays: [98, 412, 2104] },
  { title: "Paper Boats", plays: [121, 388, 1650] },
  { title: "Low Tide", plays: [64, 530, 1987] },
  { title: "Lanterns", plays: [87, 295, 2468] },
];
const periods = ["Today", "Week", "All time"];
const period = ref(0);
const liked = ref<Record<string, number>>({});

const plays = (song: (typeof songs)[number]) => song.plays[period.value]! + (liked.value[song.title] ?? 0);
const ranked = computed(() => [...songs].sort((a, b) => plays(b) - plays(a)));
const total = computed(() => songs.reduce((sum, song) => sum + plays(song), 0));
const play = (title: string) => (liked.value[title] = (liked.value[title] ?? 0) + 10);
</script>

<template>
  <Card title="Lists and numbers" api="layout-transition · text-transition">
    <div class="row">
      <button v-for="(name, i) in periods" :key="name" class="btn" :class="{ on: period === i }" @click="period = i">
        {{ name }}
      </button>
      <span class="total">{{ total.toLocaleString("en") }}</span>
      <span class="faint">plays</span>
    </div>
    <div class="chart">
      <div v-for="song in ranked" :key="song.title" class="song" @click="play(song.title)">
        <span class="name">{{ song.title }}</span>
        <span class="plays">{{ plays(song).toLocaleString("en") }}</span>
      </div>
    </div>
    <p class="faint">
      Pick a period, or click a song until it overtakes the one above. No script runs while they move.
    </p>
  </Card>
</template>

<style scoped>
.total {
  margin-left: auto;
  font-size: 20px;
  font-weight: 700;
}
.total,
.plays {
  font-variant-numeric: tabular-nums;
  text-transition: numeric 350ms ease-out;
}
.chart {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.song {
  display: flex;
  justify-content: space-between;
  padding: 10px 14px;
  border-radius: 10px;
  border: 1px solid var(--line);
  background: #1d1d2a;
  font-size: 13px;
  cursor: pointer;
  layout-transition: 450ms spring(0.2);
}
.song:hover {
  border-color: var(--accent);
}
.name {
  font-weight: 600;
}
.plays {
  color: var(--text-muted);
}
</style>
