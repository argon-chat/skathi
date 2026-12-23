<script setup lang="ts">
import { ref } from "@skathi-native/runtime";

const tabs = [
  { name: "Files", rows: ["Harbour at dawn", "Trip budget", "Reading list"] },
  { name: "Recent activity", rows: ["Ada renamed Trip budget", "Noor added two photos", "Emil left a comment"] },
  { name: "People", rows: ["Ada Lind", "Noor Haddad", "Emil Berg"] },
  { name: "Notifications", rows: ["Comments and mentions", "New members", "Weekly summary"] },
];
const current = ref(0);
</script>

<template>
  <main class="page">
    <nav class="tabs" role="tablist">
      <button
        v-for="(tab, i) in tabs"
        :key="tab.name"
        class="tab"
        role="tab"
        :aria-selected="current === i"
        :data-demo="`tab-${i}`"
        @click="current = i"
      >
        {{ tab.name }}
      </button>
      <span class="underline" />
    </nav>
    <div v-for="row in tabs[current]!.rows" :key="row" class="row">{{ row }}</div>
  </main>
</template>

<style scoped>
.page {
  padding: 56px 90px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.tabs {
  position: relative;
  display: flex;
  gap: 34px;
  margin-bottom: 18px;
  border-bottom: 1px solid var(--border);
}
.tab {
  height: 56px;
  padding: 0;
  color: var(--muted);
  font-size: 20px;
  font-weight: 600;
}
.tab[aria-selected="true"] {
  anchor-name: --selected;
  color: var(--text);
}
.underline {
  position: absolute;
  bottom: 0;
  left: anchor(--selected left);
  width: anchor-size(--selected width);
  height: 4px;
  border-radius: 2px;
  background: var(--lilac);
  transition:
    left 260ms ease,
    width 260ms ease;
}
.row {
  height: 84px;
  box-sizing: border-box;
  padding: 0 24px;
  display: flex;
  align-items: center;
  border-radius: 16px;
  border: 1px solid var(--border);
  background: var(--row);
  font-size: 18px;
}
</style>
