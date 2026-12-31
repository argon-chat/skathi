<script setup lang="ts">
import { ref } from "vue";
import { audit, release, verify, write } from "./model";

const status = ref("Ready");

async function check() {
  status.value = await verify();
}
</script>
<template>
  <main>
    <h1>GC write barriers</h1>
    <span>{{ status }}</span>
    <button @click="status = write()">Store</button>
    <button @click="check">Verify</button>
    <button @click="status = release()">Reset owners</button>
    <button @click="status = audit()">Audit</button>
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
