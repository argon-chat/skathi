<script setup lang="ts">
import { nextTick, ref } from "vue";

// Nothing here changes with the view, so whatever draws while the picture moves is the program's.
const names = ref<Record<number, string>>({});
const renaming = ref<{ id: number; title: string } | null>(null);
const field = ref<HTMLInputElement | null>(null);

async function rename(asked: { id: number; title: string }) {
  renaming.value = { ...asked };
  await nextTick();
  field.value?.focus();
}
function finish() {
  const asked = renaming.value;
  renaming.value = null;
  if (asked) names.value = { ...names.value, [asked.id]: asked.title };
}
</script>

<template>
  <node-graph
    class="graph"
    tabindex="0"
    aria-label="Graph"
    :names="JSON.stringify(names)"
    @rename="rename($event.detail)"
  >
    <template v-if="renaming">
      <input ref="field" v-model="renaming.title" class="rename" @keydown.enter="finish" />
      <span class="note">node {{ renaming.id }}</span>
    </template>
  </node-graph>
</template>

<style scoped>
.graph {
  --grid: #10131a;
  --wire: #202020;
  --accent: #202020;
  display: block;
  position: relative;
  box-sizing: border-box;
  width: calc(100% - 40px);
  height: calc(100% - 40px);
  margin: 20px;
  overflow: hidden;
  color: #e6e8ec;
  background: #101216;
}
.rename {
  position: absolute;
  position-anchor: --title;
  position-area: center;
  position-scale: anchor;
  box-sizing: border-box;
  width: anchor-size(width);
  height: anchor-size(height);
  padding: 0 8px;
  border: 1px solid #00ff00;
  color: #ffffff;
  background: #000000;
  font: inherit;
}
.note {
  position: absolute;
  position-anchor: --title;
  top: calc(anchor(bottom) + 4px);
  left: anchor(left);
  width: 60px;
  height: 20px;
  background: #ff00ff;
}
.node {
  border: 1px solid #0000ff;
  background: #181818;
}
</style>
