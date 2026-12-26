<script setup lang="ts">
import { nextTick, ref } from "vue";

// Nothing here changes with the view, so whatever draws while the picture moves is the program's.
const names = ref<Record<number, string>>({});
const renaming = ref<{ id: number; title: string } | null>(null);
const field = ref<HTMLInputElement | null>(null);
const round = ref(0);
/** What else stands by the title: `hint`, `panel` or `rows`. */
const extra = ref("");
const faded = ref(false);
const amount = ref("0");
const share = ref("0");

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

const heard: { view: unknown } = { view: null };
/** A new graph, with the view it starts with. */
function reset() {
  renaming.value = null;
  names.value = {};
  extra.value = "";
  faded.value = false;
  amount.value = share.value = "0";
  heard.view = { scale: 1, x: 24, y: 24 };
  round.value++;
}
reset();

Object.assign(globalThis, {
  page: {
    heard,
    reset,
    show: (what: string) => (extra.value = what),
    fade: () => (faded.value = true),
  },
});
</script>

<template>
  <node-graph
    :key="round"
    class="graph"
    :class="{ faded }"
    tabindex="0"
    :names="JSON.stringify(names)"
    @rename="rename($event.detail)"
    @view="heard.view = $event.detail"
  >
    <template v-if="renaming">
      <input ref="field" v-model="renaming.title" class="rename" @keydown.enter="finish" />
      <span class="note">node {{ renaming.id }}</span>
      <span v-if="extra === 'hint'" class="hint">a title</span>
      <div v-if="extra === 'panel'" class="panel">
        <input v-model="amount" class="amount" type="number" />
        <input v-model="share" class="share" type="range" min="0" max="100" />
        <div class="scroller"><div class="long" /></div>
      </div>
      <div v-if="extra === 'rows'" class="rows">
        <div v-for="row in 150" :key="row" class="stripe" />
      </div>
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
.faded {
  opacity: 0.9;
}
.rename {
  anchor-name: --field;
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
.hint {
  position: absolute;
  position-anchor: --field;
  top: anchor(bottom);
  left: anchor(right);
  width: 50px;
  height: 20px;
  background: #ffff00;
}
.panel {
  position: absolute;
  position-anchor: --title;
  position-scale: anchor;
  top: calc(anchor(bottom) + 10px);
  left: anchor(left);
  display: flex;
  flex-direction: column;
  width: 160px;
  height: 120px;
  background: #303030;
}
.amount,
.share {
  box-sizing: border-box;
  width: 160px;
  height: 24px;
  margin: 0;
  color: #000000;
}
.scroller {
  width: 160px;
  height: 72px;
  overflow-y: auto;
}
.long {
  height: 720px;
}
.rows {
  position: absolute;
  position-anchor: --title;
  position-visibility: always;
  top: anchor(bottom);
  left: calc(anchor(left) + 70px);
  width: 60px;
}
.stripe {
  height: 20px;
  background: #00ffff;
}
.node {
  border: 1px solid #0000ff;
  background: #181818;
}
</style>
