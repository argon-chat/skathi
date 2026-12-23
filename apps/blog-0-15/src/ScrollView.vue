<script setup lang="ts">
const stops = [
  { name: "Oslo", km: 0, fill: "linear-gradient(120deg, #38bdf8, #6366f1)" },
  { name: "Hamar", km: 126, fill: "linear-gradient(120deg, #4ade80, #0d9488)" },
  { name: "Lillehammer", km: 184, fill: "linear-gradient(120deg, #67e8f9, #818cf8)" },
  { name: "Dombås", km: 343, fill: "linear-gradient(120deg, #fbbf24, #f97316)" },
  { name: "Trondheim", km: 553, fill: "linear-gradient(120deg, #fb7185, #c026d3)" },
  { name: "Mosjøen", km: 959, fill: "linear-gradient(120deg, #8b9dff, #b48cff)" },
  { name: "Fauske", km: 1227, fill: "linear-gradient(120deg, #2dd4bf, #2563eb)" },
  { name: "Bodø", km: 1282, fill: "linear-gradient(120deg, #f472b6, #7c3aed)" },
];
</script>

<template>
  <main class="page">
    <div class="progress" />
    <div class="stops" data-demo="stops">
      <div v-for="stop in stops" :key="stop.name" class="stop" :style="{ background: stop.fill }">
        <span class="name">{{ stop.name }}</span>
        <span class="km">{{ stop.km }} km</span>
      </div>
    </div>
  </main>
</template>

<style scoped>
.page {
  position: relative;
  height: 100%;
  background: #17161ea6;
  timeline-scope: --journey;
}
.stops {
  height: 100%;
  box-sizing: border-box;
  padding: 40px 110px;
  display: flex;
  flex-direction: column;
  gap: 18px;
  overflow-y: auto;
  scrollbar-width: none;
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
  height: 6px;
  z-index: 1;
  background: var(--lilac);
  transform-origin: left;
  animation: fill linear both;
  animation-timeline: --journey;
}
@keyframes pass {
  entry 0% {
    opacity: 0;
    transform: translateY(40px) scale(0.75);
  }
  entry 100% {
    opacity: 1;
    transform: translateY(0px) scale(1);
  }
  exit 0% {
    opacity: 1;
    transform: translateY(0px) scale(1);
  }
  exit 100% {
    opacity: 0;
    transform: translateY(-40px) scale(0.75);
  }
}
.stop {
  height: 124px;
  flex-shrink: 0;
  box-sizing: border-box;
  padding: 22px 26px;
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  border-radius: 24px;
  color: #ffffff;
  animation: pass linear both;
  animation-timeline: view();
}
.name {
  font-size: 28px;
  font-weight: 700;
}
.km {
  font-size: 16px;
  font-weight: 600;
}
</style>
