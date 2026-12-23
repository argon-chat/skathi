<script setup lang="ts">
import { ref } from "@skathi-native/runtime";

const easings = [
  { name: "ease-out", class: "ease" },
  { name: "spring()", class: "spring" },
  { name: "spring(0.3)", class: "bouncy" },
];
const open = ref(false);
</script>

<template>
  <main class="page">
    <div v-for="easing in easings" :key="easing.name" class="lane">
      <div class="panel" :class="[easing.class, { open }]"><span class="line wide" /><span class="line" /></div>
      <code class="name">{{ easing.name }}</code>
    </div>
    <button class="toggle" data-demo="toggle" @click="open = !open">{{ open ? "Close" : "Open" }}</button>
  </main>
</template>

<style scoped>
.page {
  padding: 36px 60px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 16px;
}
.lane {
  position: relative;
  width: 780px;
  height: 126px;
  box-sizing: border-box;
  overflow: hidden;
  border-radius: 18px;
  border: 1px solid var(--border);
  background: #211f2ab8;
}
.name {
  position: absolute;
  right: 22px;
  top: 50px;
  font-size: 18px;
  color: var(--muted);
}
.panel {
  position: absolute;
  top: 0;
  bottom: 0;
  left: -100px;
  width: 440px;
  box-sizing: border-box;
  padding-left: 140px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 14px;
  background: var(--lilac);
  transform: translateX(-340px);
}
.panel.open {
  transform: translateX(0px);
}
.ease {
  transition: transform 800ms ease-out;
}
.spring {
  transition: transform 800ms spring();
}
.bouncy {
  transition: transform 800ms spring(0.3);
}
.line {
  width: 130px;
  height: 12px;
  border-radius: 6px;
  background: #1d142440;
}
.wide {
  width: 220px;
  background: #1d142480;
}
.toggle {
  width: 140px;
  height: 48px;
  margin-top: 2px;
  border-radius: 14px;
  background: var(--text);
  color: #1d1424;
  font-size: 17px;
  font-weight: 600;
}
</style>
