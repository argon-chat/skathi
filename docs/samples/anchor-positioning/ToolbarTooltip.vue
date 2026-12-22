<script setup lang="ts">
import { ref } from "vue";

const tools = [
  { icon: "↶", label: "Undo" },
  { icon: "↷", label: "Redo" },
  { icon: "⌕", label: "Find in this document" },
];
const label = ref("");
</script>

<template>
  <div class="toolbar">
    <button
      v-for="tool in tools"
      :key="tool.label"
      :aria-label="tool.label"
      @mouseenter="label = tool.label"
      @mouseleave="label = ''"
    >
      {{ tool.icon }}
    </button>
  </div>
  <div v-if="label" class="tooltip" role="tooltip">{{ label }}</div>
</template>

<style scoped>
/* #region css */
.toolbar button:hover {
  anchor-name: --hovered;
}
.tooltip {
  position: fixed;
  position-anchor: --hovered;
  position-area: bottom;
  position-try-fallbacks: flip-block;
  margin-top: 6px;
  pointer-events: none;
}
/* #endregion css */
.toolbar {
  display: flex;
  gap: 4px;
}
.tooltip {
  padding: 4px 8px;
  border-radius: 6px;
  background: #2a2a2e;
}
</style>
