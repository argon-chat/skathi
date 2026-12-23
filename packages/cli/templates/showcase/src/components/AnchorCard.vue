<script setup lang="ts">
import { ref } from "vue";
import Card from "./Card.vue";

const tabs = ["Notes", "Bookmarks", "Shared with me", "Bin"];
const tab = ref(0);
const orders = ["Name", "Date changed", "Size"];
const order = ref(orders[0]!);
const open = ref(false);
const choose = (name: string) => {
  order.value = name;
  open.value = false;
};
</script>

<template>
  <Card title="Anchor positioning" api="anchor-name · position-area · anchor()">
    <div class="tabs">
      <button v-for="(name, i) in tabs" :key="name" class="tab" :class="{ current: tab === i }" @click="tab = i">
        {{ name }}
      </button>
      <span class="underline" />
    </div>
    <div class="row sort">
      <button class="btn trigger" @click="open = !open">Sort: {{ order }}</button>
      <div v-if="open" class="menu" role="menu">
        <button v-for="name in orders" :key="name" class="entry" role="menuitem" @click="choose(name)">
          {{ name }}
        </button>
      </div>
    </div>
    <p class="faint">
      The underline and the menu are placed by CSS. Scroll with the menu open: it follows its button and flips when
      there is no room below.
    </p>
  </Card>
</template>

<style scoped>
.tabs {
  position: relative;
  display: flex;
  gap: 4px;
  anchor-scope: --current;
}
.tab {
  padding: 8px 12px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  font-size: 13px;
  cursor: pointer;
}
.tab.current {
  color: var(--text);
  anchor-name: --current;
}
.underline {
  position: absolute;
  top: anchor(--current bottom);
  left: anchor(--current left);
  width: anchor-size(--current width);
  height: 2px;
  border-radius: 1px;
  background: var(--accent);
  transition:
    left 350ms spring(0.2),
    width 350ms spring(0.2);
}
.sort {
  anchor-scope: --sort;
}
.trigger {
  anchor-name: --sort;
}
.menu {
  position: fixed;
  z-index: 10;
  position-anchor: --sort;
  position-area: bottom span-right;
  position-try-fallbacks: flip-block;
  min-width: anchor-size(width);
  margin: 6px 0;
  padding: 4px;
  display: flex;
  flex-direction: column;
  border-radius: 10px;
  border: 1px solid var(--line-strong);
  background: #1d1d2a;
  box-shadow: 0 12px 24px -8px #000000cc;
}
.entry {
  padding: 8px 12px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text);
  font-size: 13px;
  text-align: left;
  cursor: pointer;
}
.entry:hover {
  background: var(--surface-strong);
}
</style>
