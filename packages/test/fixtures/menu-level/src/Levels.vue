<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useTemplateRef, watch, type VNodeRef } from "vue";
import { bindSubmenuTrigger, createMenuLevel, selectMenuItem } from "@skathi-native/runtime";

const { events } = defineProps<{ events: string[] }>();
const emit = defineEmits<{ select: [text: string] }>();
const file = ref<string>();
const topOpen = ref(false);
const speedOpen = ref(false);
const fineOpen = ref(false);
const trigger = useTemplateRef<HTMLElement>("trigger");
const fineTrigger = useTemplateRef<HTMLElement>("fineTrigger");
const top = createMenuLevel<string>({
  appearance: () => ({ backdrop: "none" }),
  aim: () => "motion",
  onopen(context) {
    topOpen.value = true;
    file.value = context;
    events.push("top open " + context);
  },
  onclose(reason) {
    topOpen.value = false;
    events.push("top " + reason);
  },
});
const speed = createMenuLevel({
  onopen() {
    speedOpen.value = true;
    events.push("speed open");
  },
  onclose(reason) {
    speedOpen.value = false;
    events.push("speed " + reason);
  },
});
const fine = createMenuLevel({
  onopen: () => (fineOpen.value = true),
  onclose: () => (fineOpen.value = false),
});
const topRoot: VNodeRef = (el) => top.attach(el as HTMLElement | null);
const speedRoot: VNodeRef = (el) => speed.attach(el as HTMLElement | null);
const fineRoot: VNodeRef = (el) => fine.attach(el as HTMLElement | null);
watch(trigger, (el, _, cleanup) => {
  if (el) cleanup(bindSubmenuTrigger(el, (options) => speed.openSubmenu(el, options)));
});
onBeforeUnmount(top.close);

defineExpose({
  openTop: (x: number, y: number, context: string) => top.open({ x, y }, context),
  async openTopWithSpeed() {
    top.open({ x: 12, y: 40 }, "Keyboard");
    await nextTick();
    if (trigger.value) speed.openSubmenu(trigger.value, { keyboard: true });
  },
  async openAll(owner: Element) {
    top.open({ x: 12, y: 40, owner }, "All");
    await nextTick();
    if (trigger.value) speed.openSubmenu(trigger.value);
    await nextTick();
    if (fineTrigger.value) fine.openSubmenu(fineTrigger.value);
  },
  levelState: () => [top.isOpen, speed.isOpen].join(),
});
</script>

<template>
  <div v-if="topOpen" :ref="topRoot" class="panel" role="menu" aria-label="Playback" @mousedown.prevent>
    <button class="row" role="menuitem" @click="selectMenuItem($event, false, () => emit('select', 'Played ' + file))">
      Play
    </button>
    <button
      ref="trigger"
      class="row"
      role="menuitem"
      aria-haspopup="menu"
      :aria-expanded="speedOpen"
      @click="speed.openSubmenu($event.currentTarget as Element, { keyboard: $event.detail === 0 })"
    >
      Speed
    </button>
  </div>
  <div v-if="speedOpen" :ref="speedRoot" class="panel" role="menu" aria-label="Speed" @mousedown.prevent>
    <button class="row" role="menuitem" @click="speed.close()">Done</button>
    <button class="row" role="menuitem" @click="selectMenuItem($event, false, () => emit('select', 'Faster'))">
      Faster
    </button>
    <button ref="fineTrigger" class="row" role="menuitem" aria-haspopup="menu">Fine</button>
  </div>
  <div v-if="fineOpen" :ref="fineRoot" class="panel" role="menu" aria-label="Fine" @mousedown.prevent>
    <button class="row" role="menuitem">Slower</button>
  </div>
</template>

<style>
.panel {
  min-width: 140px;
  padding: 4px;
  background: #fff;
  color: #111;
}
.row {
  display: block;
  width: 100%;
  height: 24px;
  text-align: left;
}
.row[data-active] {
  background: #cde;
}
</style>
