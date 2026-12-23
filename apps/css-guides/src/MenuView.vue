<script setup lang="ts">
import { ref } from "@skathi-native/runtime";

const files = [
  { name: "Harbour at dawn", note: "Edited an hour ago", color: "#38bdf8" },
  { name: "Trip budget", note: "Edited yesterday", color: "#4ade80" },
  { name: "Reading list", note: "Edited on Monday", color: "#fbbf24" },
  { name: "Kitchen plan", note: "Edited on Monday", color: "#fb7185" },
  { name: "Letters to Ada", note: "Edited last week", color: "#a78bfa" },
  { name: "Garden sketches", note: "Edited last week", color: "#2dd4bf" },
  { name: "Song ideas", note: "Edited last month", color: "#f472b6" },
  { name: "Old recipes", note: "Edited last month", color: "#f97316" },
  { name: "Winter photos", note: "Edited in March", color: "#60a5fa" },
  { name: "Boat repairs", note: "Edited in March", color: "#a3e635" },
  { name: "Language notes", note: "Edited in January", color: "#c084fc" },
  { name: "First drafts", note: "Edited in January", color: "#facc15" },
];
const actions = ["Open", "Rename", "Duplicate", "Move to bin"];
const open = ref(-1);
const toggle = (i: number) => (open.value = open.value === i ? -1 : i);
</script>

<template>
  <main class="page">
    <div class="files" data-demo="files">
      <div v-for="(file, i) in files" :key="file.name" class="file">
        <span class="cover" :style="{ background: file.color }" />
        <span class="names">
          <span class="name">{{ file.name }}</span>
          <span class="muted">{{ file.note }}</span>
        </span>
        <button class="more" :class="{ open: open === i }" :data-demo="`more-${i}`" @click="toggle(i)">
          <span class="dot" /><span class="dot" /><span class="dot" />
        </button>
      </div>
    </div>
    <div v-if="open >= 0" :key="open" class="menu" role="menu">
      <button v-for="name in actions" :key="name" class="item" role="menuitem" @click="open = -1">{{ name }}</button>
    </div>
  </main>
</template>

<style scoped>
.files {
  height: 100%;
  box-sizing: border-box;
  padding: 28px 110px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  overflow-y: auto;
  scrollbar-width: none;
}
.file {
  height: 72px;
  flex-shrink: 0;
  box-sizing: border-box;
  padding: 0 16px;
  display: flex;
  align-items: center;
  gap: 16px;
  border-radius: 16px;
  border: 1px solid var(--border);
  background: var(--row);
}
.cover {
  width: 40px;
  height: 40px;
  border-radius: 10px;
}
.names {
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.name {
  font-size: 17px;
  font-weight: 600;
}
.more {
  width: 40px;
  height: 40px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  border-radius: 10px;
}
.more:hover {
  background: #ffffff14;
}
.more.open {
  anchor-name: --more;
  background: var(--lilac);
}
.dot {
  width: 4px;
  height: 4px;
  border-radius: 2px;
  background: var(--text);
}
.open .dot {
  background: #1d1424;
}
.menu {
  position: fixed;
  position-anchor: --more;
  position-area: bottom span-left;
  position-try-fallbacks: flip-block;
  margin: 6px 0;
  width: 190px;
  box-sizing: border-box;
  padding: 6px;
  display: flex;
  flex-direction: column;
  border-radius: 14px;
  border: 1px solid #ffffff1f;
  background: var(--float);
  box-shadow: 0 12px 32px #00000073;
  animation: appear 120ms ease-out;
}
@keyframes appear {
  from {
    opacity: 0;
  }
}
.item {
  height: 38px;
  padding: 0 12px;
  border-radius: 9px;
  text-align: left;
  font-size: 15px;
}
.item:hover {
  background: #ffffff14;
}
</style>
