<script setup lang="ts">
import Card from "./Card.vue";

const stops = [
  { name: "Oslo", fill: "linear-gradient(135deg, #38bdf8, #6366f1)" },
  { name: "Hamar", fill: "linear-gradient(135deg, #4ade80, #0d9488)" },
  { name: "Lillehammer", fill: "linear-gradient(135deg, #a5f3fc, #818cf8)" },
  { name: "Dombås", fill: "linear-gradient(135deg, #fbbf24, #f97316)" },
  { name: "Trondheim", fill: "linear-gradient(135deg, #fb7185, #c026d3)" },
  { name: "Mosjøen", fill: "linear-gradient(135deg, #8b9dff, #b48cff)" },
  { name: "Bodø", fill: "linear-gradient(135deg, #2dd4bf, #1e3a8a)" },
];
</script>

<template>
  <Card title="Scroll-driven" api="animation-timeline: scroll() · view()">
    <div class="journey">
      <div class="progress" />
      <div class="stops">
        <div v-for="stop in stops" :key="stop.name" class="stop" :style="{ background: stop.fill }">
          {{ stop.name }}
        </div>
      </div>
    </div>
    <p class="faint">Scroll the list. The bar and the cards follow the scroll position, with no scroll listener.</p>
  </Card>
</template>

<style scoped>
.journey {
  position: relative;
  border-radius: 12px;
  background: #00000040;
  overflow: hidden;
  timeline-scope: --journey;
}
.stops {
  height: 240px;
  padding: 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  overflow-y: auto;
  scroll-timeline: --journey;
}
@keyframes fill {
  from {
    transform: scaleX(0);
  }
  to {
    transform: scaleX(1);
  }
}
.progress {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  height: 3px;
  z-index: 1;
  background: var(--accent);
  transform-origin: left;
  animation: fill linear both;
  animation-timeline: --journey;
}
@keyframes pass {
  entry 0% {
    opacity: 0;
    transform: scale(0.8);
  }
  entry 100% {
    opacity: 1;
    transform: scale(1);
  }
  exit 0% {
    opacity: 1;
    transform: scale(1);
  }
  exit 100% {
    opacity: 0;
    transform: scale(0.8);
  }
}
.stop {
  flex-shrink: 0;
  height: 72px;
  padding: 14px;
  display: flex;
  align-items: flex-end;
  border-radius: 12px;
  color: #ffffff;
  font-size: 14px;
  font-weight: 600;
  animation: pass linear both;
  animation-timeline: view();
}
</style>
