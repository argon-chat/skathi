<script setup lang="ts">
import { ref } from "@skathi-native/runtime";
import MeshView from "./MeshView.vue";
import MotionView from "./MotionView.vue";
import ScrollView from "./ScrollView.vue";

const views = { motion: MotionView, mesh: MeshView, scroll: ScrollView };
const view = ref<keyof typeof views>("motion");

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
  --row: #211f2ab8;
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
</style>
