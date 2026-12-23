<script setup lang="ts">
import Card from "./Card.vue";

const shows = [
  { name: "Low Tide", when: "Tonight", colours: ["#0ea5e9", "#1e3a8a", "#22d3ee", "#0f766e"] },
  { name: "Glass Garden", when: "Friday", colours: ["#f97316", "#be123c", "#fbbf24", "#7f1d1d"] },
  { name: "Paper Boats", when: "Sunday", colours: ["#a855f7", "#f472b6", "#312e81", "#fb7185"] },
];
</script>

<template>
  <Card title="Mesh gradient" api="mesh-gradient()">
    <div class="mesh"><span class="aurora">Aurora</span></div>
    <p class="faint">Three columns, three rows, nine colours. The middle points drift in @keyframes.</p>
  </Card>

  <Card title="Colour filters" api="grayscale() · brightness()">
    <div class="row shows">
      <div
        v-for="show in shows"
        :key="show.name"
        class="show"
        :style="{ background: `mesh-gradient(2 2, ${show.colours.join(', ')})` }"
      >
        <span class="name">{{ show.name }}</span>
        <span class="when">{{ show.when }}</span>
      </div>
    </div>
    <p class="faint">Hover one. The filter covers the whole element, its text included.</p>
  </Card>
</template>

<style scoped>
@keyframes drift {
  from {
    background-image: mesh-gradient(
      3 3 in oklab,
      #0f172a 0% 0%,
      #3730a3 45% 0%,
      #0f172a 100% 0%,
      #0e7490 0% 40%,
      #38bdf8 28% 32%,
      #a855f7 100% 65%,
      #0f172a 0% 100%,
      #be185d 60% 100%,
      #0f172a 100% 100%
    );
  }
  to {
    background-image: mesh-gradient(
      3 3 in oklab,
      #0f172a 0% 0%,
      #0e7490 60% 0%,
      #0f172a 100% 0%,
      #3730a3 0% 65%,
      #f472b6 72% 68%,
      #38bdf8 100% 35%,
      #0f172a 0% 100%,
      #7e22ce 35% 100%,
      #0f172a 100% 100%
    );
  }
}
.mesh {
  height: 190px;
  display: flex;
  align-items: flex-end;
  padding: 18px;
  border-radius: 14px;
  animation: drift 7s ease-in-out infinite alternate;
}
.aurora {
  font-size: 26px;
  font-weight: 700;
  color: #ffffff;
}
.shows {
  gap: 12px;
}
.show {
  width: 170px;
  height: 104px;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 2px;
  border-radius: 12px;
  color: #ffffff;
  filter: grayscale(1) brightness(0.7);
  transition: filter 300ms ease;
}
.show:hover {
  filter: grayscale(0) brightness(1.1);
}
.name {
  font-size: 15px;
  font-weight: 700;
}
.when {
  padding: 2px 8px;
  align-self: flex-start;
  border-radius: 6px;
  background: #4ade80;
  color: #052e16;
  font-size: 11px;
  font-weight: 600;
}
</style>
