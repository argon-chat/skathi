<script setup lang="ts">
import { ref } from "@skathi-native/runtime";

const left = [
  { id: "undo", label: "Undo", path: "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3" },
  { id: "redo", label: "Redo", path: "m15 14 5-5-5-5M20 9H10a6 6 0 0 0 0 12h3" },
  { id: "bold", label: "Bold", path: "M7 5h6a3.5 3.5 0 0 1 0 7H7zM7 12h7a3.5 3.5 0 0 1 0 7H7z" },
  { id: "list", label: "Bulleted list", path: "M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01" },
  { id: "find", label: "Find in this document", path: "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14ZM20 20l-4-4" },
];
const right = [{ id: "share", label: "Share with everyone in the team", path: "M12 15V3m-4 4 4-4 4 4M5 12v8h14v-8" }];
const bottom = [
  { id: "words", text: "128 words", label: "About one minute to read" },
  { id: "saved", text: "Saved", label: "Every change is saved as you type" },
];
const label = ref("");
</script>

<template>
  <main class="page">
    <header class="bar top">
      <button
        v-for="tool in left"
        :key="tool.id"
        class="tool"
        :data-demo="tool.id"
        @mouseenter="label = tool.label"
        @mouseleave="label = ''"
      >
        <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#edeaf3" stroke-width="2">
          <path :d="tool.path" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
      </button>
      <span class="gap" />
      <button
        v-for="tool in right"
        :key="tool.id"
        class="tool"
        :data-demo="tool.id"
        @mouseenter="label = tool.label"
        @mouseleave="label = ''"
      >
        <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#edeaf3" stroke-width="2">
          <path :d="tool.path" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
      </button>
    </header>

    <article class="paper">
      <h1>Harbour at dawn</h1>
      <p>
        The boats came in before the light did. We heard them first: a low engine, a rope on wood, somebody laughing.
      </p>
      <p>By six the whole quay smelled of salt and coffee, and the gulls had started their argument about breakfast.</p>
      <p>I bought two mackerel wrapped in paper and walked home the long way, past the lighthouse.</p>
    </article>

    <footer class="bar bottom">
      <button
        v-for="item in bottom"
        :key="item.id"
        class="tool text"
        :data-demo="item.id"
        @mouseenter="label = item.label"
        @mouseleave="label = ''"
      >
        {{ item.text }}
      </button>
    </footer>

    <div v-if="label" class="tooltip" role="tooltip">{{ label }}</div>
  </main>
</template>

<style scoped>
.page {
  display: flex;
  flex-direction: column;
}
.bar {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 12px;
  background: #211f2ab8;
}
.top {
  height: 64px;
  border-bottom: 1px solid var(--border);
}
.bottom {
  height: 48px;
  justify-content: space-between;
  border-top: 1px solid var(--border);
}
.gap {
  flex: 1;
}
.tool {
  width: 42px;
  height: 42px;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 11px;
}
.text {
  width: auto;
  height: 32px;
  padding: 0 12px;
  color: var(--muted);
  font-size: 14px;
}
.tool:hover {
  anchor-name: --hovered;
  background: #ffffff1a;
}
.tooltip {
  position: fixed;
  position-anchor: --hovered;
  position-area: bottom;
  position-try-fallbacks: flip-block;
  margin: 8px 0;
  padding: 8px 13px;
  border-radius: 10px;
  background: var(--lilac);
  color: #1d1424;
  font-size: 15px;
  font-weight: 600;
  white-space: nowrap;
  pointer-events: none;
}
.paper {
  flex: 1;
  padding: 44px 150px 0;
}
h1 {
  margin: 0 0 18px;
  font-size: 32px;
}
p {
  margin: 0 0 14px;
  font-size: 17px;
  line-height: 1.6;
  color: #cfcad9;
}
</style>
