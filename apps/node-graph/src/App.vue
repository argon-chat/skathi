<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { SkWindow, type SkWindowTarget } from "@skathi-native/runtime";

const light = ref(false);
const locked = ref(false);
const count = ref(12);
const selected = ref<number[]>([]);
const moved = ref<SkathiElements.Moved | null>(null);
const view = ref<SkathiElements.Shown>({ scale: 1, x: 24, y: 24 });

const names = ref<Record<number, string>>({});
const renaming = ref<SkathiElements.Rename | null>(null);
const field = ref<HTMLInputElement | null>(null);

async function rename(asked: SkathiElements.Rename) {
  renaming.value = { ...asked };
  await nextTick();
  field.value?.focus();
  field.value?.select();
}
function finish(keep: boolean) {
  const asked = renaming.value;
  renaming.value = null;
  if (keep && asked?.title.trim()) names.value = { ...names.value, [asked.id]: asked.title.trim() };
}

// Other nodes, so the one with the field on it is gone.
watch(count, () => (renaming.value = null));

const popped = ref(false);
const win = ref<{ el: SkWindowTarget | null } | null>(null);
const target = computed(() => win.value?.el ?? null);
</script>

<template>
  <main class="app" :class="{ light }">
    <header class="toolbar">
      <button class="tool theme" @click="light = !light">{{ light ? "Dark" : "Light" }}</button>
      <button class="tool lock" @click="locked = !locked">{{ locked ? "Unlock" : "Lock" }}</button>
      <button class="tool more" @click="count += 12">More nodes</button>
      <button class="tool pop" @click="popped = !popped">{{ popped ? "Bring back" : "Pop out" }}</button>
      <output class="scale">{{ Math.round(view.scale * 100) }}%</output>
    </header>

    <div class="body">
      <section class="stage">
        <Teleport :to="target" :disabled="!popped || !target">
          <node-graph
            class="graph"
            :class="{ light }"
            tabindex="0"
            aria-label="Graph"
            :count="count"
            :locked="locked"
            :names="JSON.stringify(names)"
            @select="selected = $event.detail"
            @move="moved = $event.detail"
            @rename="rename($event.detail)"
            @view="view = $event.detail"
          >
            <input
              v-if="renaming"
              ref="field"
              v-model="renaming.title"
              class="rename"
              aria-label="Title"
              @keydown.enter="finish(true)"
              @keydown.esc="finish(false)"
              @blur="finish(true)"
            />
            <p class="hint">Drag nodes or the background, zoom with Ctrl and the wheel</p>
          </node-graph>
        </Teleport>
      </section>

      <aside class="inspector">
        <h1>Selection</h1>
        <p class="selected">{{ selected.length ? selected.join(", ") : "nothing" }}</p>
        <p v-if="moved" class="moved">
          {{ moved.cancelled ? "gave up" : "moved" }} {{ Math.round(moved.dx) }}, {{ Math.round(moved.dy) }}
        </p>
      </aside>
    </div>

    <SkWindow
      v-if="popped"
      ref="win"
      title="Graph"
      :bounds="{ x: 80, y: 80, width: 560, height: 420 }"
      @close="popped = false"
    />
  </main>
</template>

<style scoped>
.app,
.graph {
  --bg: #17191d;
  --panel: #22252b;
  --line: #3a3f48;
  --grid: #262a31;
  --wire: #5f6b80;
  --fg: #e6e8ec;
  --muted: #9aa1ad;
  --accent: #6f9bff;
  --pick: #ffb454;
  color: var(--fg);
  font:
    13px/18px "Segoe UI",
    "SF Pro Text",
    sans-serif;
}
.app.light,
.graph.light {
  --bg: #f2f3f5;
  --panel: #ffffff;
  --line: #c9cdd4;
  --grid: #e3e5ea;
  --wire: #9aa5b8;
  --fg: #1b1d21;
  --muted: #626a76;
  --accent: #2f62d9;
  --pick: #c46a00;
}
.app {
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--bg);
}
.toolbar {
  display: flex;
  flex: none;
  height: 48px;
  align-items: center;
  gap: 8px;
  padding: 0 12px;
  background: var(--panel);
  border-bottom: 1px solid var(--line);
}
.tool {
  height: 28px;
  padding: 0 12px;
  border: 1px solid var(--line);
  border-radius: 6px;
  color: inherit;
  background: none;
}
.scale {
  margin-left: auto;
  color: var(--muted);
}
.body {
  display: flex;
  flex: 1;
  min-height: 0;
}
.stage {
  flex: 1;
  min-width: 0;
  position: relative;
  overflow: hidden;
}
.graph {
  display: block;
  position: relative;
  box-sizing: border-box;
  width: 100%;
  height: 100%;
  background: var(--bg);
  overflow: hidden;
  outline: none;
  touch-action: none;
  user-select: none;
}
.hint {
  position: absolute;
  left: 12px;
  bottom: 12px;
  margin: 0;
  color: var(--muted);
  pointer-events: none;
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
  border: 1px solid var(--accent);
  border-radius: 7px 7px 0 0;
  color: var(--fg);
  background: var(--bg);
  font: inherit;
  font-weight: 600;
  text-align: center;
  outline: none;
}
.inspector {
  flex: none;
  width: 220px;
  padding: 12px;
  background: var(--panel);
  border-left: 1px solid var(--line);
}
h1 {
  margin: 0 0 8px;
  font-size: 13px;
}
p {
  margin: 0 0 8px;
}

/* What the program paints: its boxes are children of the element. */
.node {
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--panel);
  box-shadow: 0 4px 12px rgb(0 0 0 / 0.3);
}
.node:hover {
  border-color: var(--accent);
}
.node.selected {
  border-color: var(--pick);
}
.head {
  line-height: 28px;
  font-weight: 600;
  text-align: center;
  border-radius: 7px 7px 0 0;
  background: linear-gradient(90deg, color-mix(in srgb, var(--accent) 45%, var(--panel)), var(--panel));
}
.node:hover .head {
  color: var(--accent);
}
.row {
  line-height: 20px;
  font-size: 12px;
  text-align: center;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--muted);
}
.badge {
  line-height: 24px;
  text-align: center;
  font-size: 12px;
  color: var(--muted);
  border-radius: 12px;
  background: var(--panel);
}
</style>
