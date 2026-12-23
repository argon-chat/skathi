<script setup lang="ts">
import { ref } from "@skathi-native/runtime";
import MenuView from "./MenuView.vue";
import PanelView from "./PanelView.vue";
import TabsView from "./TabsView.vue";
import TooltipView from "./TooltipView.vue";

const views = { menu: MenuView, tooltip: TooltipView, tabs: TabsView, panel: PanelView };
const view = ref<keyof typeof views>("menu");

(globalThis as Record<string, unknown>).__clips = {
  show(id: keyof typeof views) {
    view.value = id;
    return "ok";
  },
};
</script>

<template>
  <component :is="views[view]" />
</template>

<style>
:root {
  color-scheme: dark;
  --text: #edeaf3;
  --muted: #a09aad;
  --row: #262431;
  --float: #34313f;
  --border: #ffffff14;
  --lilac: #c9a7f5;
}
html,
body {
  margin: 0;
  height: 100%;
  background: transparent;
  color: var(--text);
  font-family: system-ui, sans-serif;
  user-select: none;
}
button {
  border: none;
  background: transparent;
  color: inherit;
  font: inherit;
}
.page {
  position: relative;
  height: 100%;
  box-sizing: border-box;
  background: #17161ea6;
}
.muted {
  color: var(--muted);
  font-size: 14px;
}
</style>
