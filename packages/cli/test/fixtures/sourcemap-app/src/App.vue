<template>
  <div class="app">
    <p>{{ greeting }}</p>
    <button @click="explode(count)">{{ label }}</button>
  </div>
</template>

<script setup lang="ts">
import { ref } from "vue";

interface Props {
  label: string;
}
defineProps<Props>();

const greeting = ref("Привет, мир — ünïcödé");
const count = ref(0);

function explode(n: number): void {
  count.value = n + greeting.value.length;
  if (count.value > 1000) return;
  throw new Error("sk-map-vue-token " + count.value);
}
</script>

<style scoped>
.app {
  padding: 4px;
}
</style>
