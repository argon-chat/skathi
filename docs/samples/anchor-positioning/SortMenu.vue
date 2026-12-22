<script setup lang="ts">
import { ref } from "vue";

const orders = ["Name", "Date changed", "Size"];
const order = ref(orders[0]);
const open = ref(false);

function choose(name: string) {
  order.value = name;
  open.value = false;
}
</script>

<template>
  <div class="sort">
    <button class="trigger" @click="open = !open">Sort: {{ order }}</button>
    <div v-if="open" class="menu" role="menu">
      <button v-for="name in orders" :key="name" role="menuitem" @click="choose(name)">{{ name }}</button>
    </div>
  </div>
</template>

<style scoped>
/* #region css */
.sort {
  anchor-scope: --trigger;
}
.trigger {
  anchor-name: --trigger;
}
.menu {
  position: fixed;
  position-anchor: --trigger;
  position-area: bottom span-right;
  position-try-fallbacks:
    flip-block,
    flip-inline,
    flip-block flip-inline;
  min-width: anchor-size(width);
}
/* #endregion css */
.menu {
  display: flex;
  flex-direction: column;
  padding: 4px;
  border-radius: 8px;
  background: #2a2a2e;
}
</style>
