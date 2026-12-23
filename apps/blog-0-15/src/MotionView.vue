<script setup lang="ts">
import { computed, ref } from "@skathi-native/runtime";

const songs = [
  { title: "Night Train", artist: "Mira Holm", cover: "sea", plays: [1298, 8412, 42104] },
  { title: "Paper Boats", artist: "The Lanterns", cover: "dusk", plays: [1121, 9388, 31650] },
  { title: "Low Tide", artist: "Ossian", cover: "moss", plays: [964, 10530, 28987] },
  { title: "Glass Garden", artist: "Juno Vale", cover: "ember", plays: [787, 7295, 56468] },
];
const periods = ["Today", "This week", "All time"];
const period = ref(0);
const open = ref("");

const ranked = computed(() => [...songs].sort((a, b) => b.plays[period.value]! - a.plays[period.value]!));
const total = computed(() => songs.reduce((sum, song) => sum + song.plays[period.value]!, 0));
const toggle = (title: string) => (open.value = open.value === title ? "" : title);
</script>

<template>
  <main class="page">
    <header class="head">
      <nav class="tabs">
        <span class="pill" />
        <button
          v-for="(name, i) in periods"
          :key="name"
          class="tab"
          :class="{ current: period === i }"
          :data-demo="`tab-${i}`"
          @click="period = i"
        >
          {{ name }}
        </button>
      </nav>
      <div class="sum">
        <span class="total">{{ total.toLocaleString("en") }}</span>
        <span class="muted">plays</span>
      </div>
    </header>

    <div class="chart">
      <div
        v-for="song in ranked"
        :key="song.title"
        class="song"
        :class="{ open: open === song.title }"
        :data-demo="song.cover"
        @click="toggle(song.title)"
      >
        <span class="cover" :class="song.cover" />
        <span class="names">
          <span class="title">{{ song.title }}</span>
          <span class="muted">{{ song.artist }}</span>
        </span>
        <span class="plays">{{ song.plays[period]!.toLocaleString("en") }}</span>
      </div>
    </div>
  </main>
</template>

<style scoped>
.page {
  height: 100%;
  box-sizing: border-box;
  padding: 36px 44px;
  display: flex;
  flex-direction: column;
  gap: 24px;
  background: #17161ea6;
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.tabs {
  position: relative;
  display: flex;
  padding: 4px;
  border-radius: 14px;
  background: #0e0d1366;
}
.tab {
  position: relative;
  height: 38px;
  padding: 0 18px;
  border: none;
  background: transparent;
  color: var(--muted);
  font-size: 15px;
  font-weight: 600;
}
.tab.current {
  anchor-name: --current;
  color: #1d1424;
}
.pill {
  position: absolute;
  top: 4px;
  left: anchor(--current left);
  width: anchor-size(--current width);
  height: 38px;
  border-radius: 10px;
  background: var(--lilac);
  transition:
    left 450ms spring(0.2),
    width 450ms spring(0.2);
}
.sum {
  display: flex;
  align-items: baseline;
  gap: 8px;
}
.muted {
  color: var(--muted);
  font-size: 14px;
}
.total {
  font-size: 30px;
  font-weight: 700;
}
.total,
.plays {
  font-variant-numeric: tabular-nums;
  text-transition: numeric 600ms ease-out;
}
.chart {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.song {
  height: 76px;
  box-sizing: border-box;
  padding: 11px 20px 11px 12px;
  display: flex;
  align-items: flex-start;
  gap: 16px;
  overflow: hidden;
  border-radius: 18px;
  border: 1px solid var(--border);
  background: #262431;
  layout-transition: 550ms spring(0.25);
}
.song.open {
  height: 136px;
}
.cover {
  width: 52px;
  height: 52px;
  flex-shrink: 0;
  border-radius: 12px;
  layout-transition: 550ms spring(0.25);
}
.open .cover {
  width: 112px;
  height: 112px;
}
.names {
  flex: 1;
  height: 52px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 3px;
  layout-transition: 550ms spring(0.25);
}
.title {
  font-size: 17px;
  font-weight: 600;
}
.plays {
  height: 52px;
  line-height: 52px;
  font-size: 20px;
  font-weight: 600;
}
.sea {
  background: mesh-gradient(
    3 3,
    #0ea5e9,
    #6366f1,
    #1e3a8a,
    #22d3ee,
    #38bdf8 65% 40%,
    #6366f1,
    #0f766e,
    #22d3ee,
    #0ea5e9
  );
}
.dusk {
  background: mesh-gradient(
    3 3,
    #7c3aed,
    #a855f7,
    #f472b6,
    #4c1d95,
    #f472b6 35% 60%,
    #fb7185,
    #312e81,
    #7c3aed,
    #fbbf24
  );
}
.moss {
  background: mesh-gradient(
    3 3,
    #14532d,
    #22c55e,
    #a3e635,
    #0f766e,
    #4ade80 60% 35%,
    #22c55e,
    #134e4a,
    #0d9488,
    #14532d
  );
}
.ember {
  background: mesh-gradient(
    3 3,
    #7f1d1d,
    #f97316,
    #fbbf24,
    #be123c,
    #fb923c 40% 40%,
    #f43f5e,
    #4c0519,
    #be123c,
    #7f1d1d
  );
}
</style>
