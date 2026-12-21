<script setup lang="ts">
import { onBeforeUnmount, ref, useTemplateRef, watch, type VNodeRef } from "vue";
import { bindSubmenuTrigger, createMenuLevel, selectMenuItem } from "@skathi-native/runtime";

const file = ref<string>();
const speed = ref(1);
const topOpen = ref(false);
const speedOpen = ref(false);
const trigger = useTemplateRef<HTMLElement>("trigger");

const top = createMenuLevel<string>({
  onopen(context) {
    file.value = context;
    topOpen.value = true;
  },
  onclose: () => (topOpen.value = false),
});
const speeds = createMenuLevel({
  onopen: () => (speedOpen.value = true),
  onclose: () => (speedOpen.value = false),
});
const topRoot: VNodeRef = (el) => top.attach(el as HTMLElement | null);
const speedRoot: VNodeRef = (el) => speeds.attach(el as HTMLElement | null);

watch(trigger, (row, _, cleanup) => {
  if (row) cleanup(bindSubmenuTrigger(row, (options) => speeds.openSubmenu(row, options)));
});
onBeforeUnmount(top.close);
</script>

<template>
  <button @contextmenu="top.open($event, 'Holiday.mp4')">Holiday.mp4 at {{ speed }}×</button>

  <div v-if="topOpen" :ref="topRoot" class="panel" role="menu" :aria-label="file" @mousedown.prevent>
    <button class="row" role="menuitem" @click="selectMenuItem($event, false, () => (speed = 1))">Normal speed</button>
    <button
      ref="trigger"
      class="row"
      role="menuitem"
      aria-haspopup="menu"
      :aria-expanded="speedOpen"
      @click="speeds.openSubmenu($event.currentTarget as Element)"
    >
      Speed <span>{{ speed }}×</span>
    </button>
  </div>

  <div v-if="speedOpen" :ref="speedRoot" class="panel" role="menu" aria-label="Speed" @mousedown.prevent>
    <button
      v-for="n in [1, 1.5, 2]"
      :key="n"
      class="row"
      role="menuitemradio"
      :aria-checked="n === speed"
      @click="speed = n"
    >
      {{ n }}×
    </button>
    <button class="row" role="menuitem" @click="speeds.close()">Done</button>
  </div>
</template>

<style>
.panel {
  min-width: 180px;
  padding: 4px;
  background: Canvas;
  color: CanvasText;
}
.row {
  display: flex;
  justify-content: space-between;
  width: 100%;
  padding: 6px 10px;
}
.row[data-active],
.row[aria-checked="true"] {
  background: Highlight;
  color: HighlightText;
}
</style>
