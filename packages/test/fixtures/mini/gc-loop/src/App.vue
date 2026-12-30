<script setup lang="ts">
import { ref } from "vue";
import { iterations, nested, suspended, synchronous } from "./workload";

const result = ref("Ready");

function run() {
  result.value = "Checksum " + synchronous(iterations);
}

async function probe() {
  result.value = "Waiting";
  result.value = await suspended();
}
async function callbacks() {
  result.value = await nested(4096);
}
</script>
<template>
  <main>
    <h1>GC safepoints</h1>
    <span>{{ result }}</span>
    <button @click="run">Long loop</button>
    <button @click="probe">Suspend</button>
    <button @click="callbacks">Callbacks</button>
  </main>
</template>
<style>
main {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 24px;
  height: 100%;
  background: #13202c;
  color: #f1f8f6;
}
button {
  height: 42px;
  background: #254056;
  color: #f1f8f6;
  border-radius: 8px;
}
</style>
