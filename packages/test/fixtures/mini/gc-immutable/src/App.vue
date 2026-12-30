<script setup lang="ts">
import { ref } from "vue";
import { freeze, update, verify, drop, audit } from "./model";

const result = ref("Ready");
</script>
<template>
  <main>
    <h1>GC and frozen objects</h1>
    <span>{{ result }}</span>
    <button @click="result = freeze()">Freeze</button>
    <button @click="result = update()">Update</button>
    <button @click="result = verify()">Verify</button>
    <button @click="result = drop()">Drop</button>
    <button @click="result = audit()">Audit</button>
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
