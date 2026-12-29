<script setup lang="ts">
import { ref } from "vue";
const lines = ref<string[]>([]);
function log(s: string) {
  lines.value.push(s);
}
async function waitForValue(n: number) {
  const a = await Promise.resolve(n);
  const b = await new Promise<number>((resolve) => setTimeout(() => resolve(a + 1), 50));
  return b * 2;
}
async function run() {
  lines.value = [];
  log("start");
  queueMicrotask(() => log("queued"));
  Promise.resolve(7).then((x) => log("then " + x));
  log("sync");
  const result = await waitForValue(20);
  log("await " + result);
  try {
    await Promise.reject("reason");
    log("bad");
  } catch (e) {
    log("caught " + String(e));
  }
  const values = await Promise.all([Promise.resolve(2), Promise.resolve(3)]);
  log("all " + values.join(","));
  Promise.resolve()
    .then(() => {
      throw "error";
    })
    .catch((reason) => log("catch " + reason))
    .finally(() => log("finally"));
}
</script>
<template>
  <main>
    <h1>Microtasks</h1>
    <button @click="run">Run</button><span v-for="line in lines">{{ line }}</span>
  </main>
</template>
<style>
main {
  display: flex;
  flex-direction: column;
  gap: 12px;
  background: #142237;
  color: #f1f6fc;
  height: 100%;
  padding: 28px;
  font-size: 16px;
}
button {
  padding: 10px;
  background: #b4edcc;
  color: #10253f;
  border-radius: 10px;
}
</style>
