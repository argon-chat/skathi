<script setup lang="ts">
import { defineKeymap, SkKbd, type SkKbdKeys, type SkKeyMap } from "@skathi-native/runtime";
import { onScopeDispose, reactive, ref } from "vue";

type Row = { id: string; name: string; map?: SkKeyMap; keys?: SkKbdKeys; layout?: "xbox" };

const rows: Row[] = [
  { id: "palette", name: "Command palette", map: defineKeymap({ keys: "Mod+Shift+P", suppress: true }) },
  { id: "find", name: "Find in file", map: defineKeymap({ keys: "Mod+F", suppress: true }) },
  {
    id: "comment",
    name: "Comment line",
    map: defineKeymap({ keys: { sequence: ["Mod+K", "Mod+C"] }, suppress: true }),
  },
  { id: "zoom", name: "Zoom in", keys: ["Mod", { mouse: "wheel-up" }] },
  { id: "back", name: "Go back", keys: { mouse: "back" } },
  { id: "confirm", name: "Confirm", keys: { alternatives: ["Enter", { gamepad: "south" }] }, layout: "xbox" },
];

const lit = reactive<Record<string, boolean>>({});
const platform = ref<"windows" | "macos">("windows");
for (const row of rows) {
  if (!row.map) continue;
  onScopeDispose(
    row.map.bind(() => {
      lit[row.id] = true;
      setTimeout(() => (lit[row.id] = false), 700);
    }),
  );
}
</script>

<template>
  <div class="page">
    <div class="head">
      <span class="tag">SkKbd</span>
      <p>Shortcut hints that follow the platform, beside the actions they run.</p>
    </div>
    <div class="stage">
      <div class="card list">
        <div class="top">
          <div class="title">Shortcuts</div>
          <div class="seg" role="group" aria-label="Platform">
            <button
              v-for="p in ['windows', 'macos'] as const"
              :key="p"
              type="button"
              :class="{ on: platform === p }"
              :data-demo="`platform-${p}`"
              @click="platform = p"
            >
              {{ p === "windows" ? "Windows" : "macOS" }}
            </button>
          </div>
        </div>
        <div v-for="row in rows" :key="row.id" class="row" :class="{ lit: lit[row.id] }" :data-demo="row.id">
          <span class="name">{{ row.name }}</span>
          <SkKbd v-if="row.map" :map="row.map" :platform="platform" />
          <SkKbd v-else :keys="row.keys" :platform="platform" :gamepad-layout="row.layout" />
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.head .tag {
  font-size: 13px;
}
.stage {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
}
.list {
  width: 620px;
  padding: 22px 18px 14px;
  display: flex;
  flex-direction: column;
}
.top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 12px 12px;
}
.title {
  font-family: var(--font-display);
  font-size: 20px;
  font-weight: 600;
}
.seg {
  display: flex;
  padding: 3px;
  border-radius: 10px;
  background: #ffffff0d;
}
.seg button {
  height: 30px;
  padding: 0 14px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--muted);
  font-family: var(--font);
  font-size: 13px;
}
.seg button.on {
  background: var(--surface-hover);
  color: var(--text);
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 56px;
  padding: 0 12px;
  border-radius: 10px;
  transition: background-color 380ms ease;
}
.row + .row {
  border-top: 1px solid var(--border);
}
.row.lit {
  background: var(--accent-bg);
  transition-duration: 60ms;
}
.name {
  font-size: 15px;
}
.row .sk-kbd {
  font-size: 15px;
}
</style>
