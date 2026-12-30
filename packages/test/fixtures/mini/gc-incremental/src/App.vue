<script setup lang="ts">
import { ref } from "vue";
import { mutate, inspectGraph, replace, inspectArrays, clearArrays } from "./graph";

const result = ref("Ready");
const weak: WeakRef<Uint32Array>[] = [];
let slot = 0;

function change() {
  result.value = mutate();
}
function verify() {
  result.value = inspectGraph();
}
function rotate() {
  weak[slot++ % 18] = new WeakRef(replace());
  result.value = inspectArrays();
}
function drop() {
  clearArrays();
  result.value = inspectArrays();
}
function count() {
  let live = 0;
  for (let i = 0; i < weak.length; i++) {
    if (weak[i]!.deref() !== undefined) live++;
  }
  result.value = inspectArrays() + " / live " + live;
}
</script>
<template>
  <main>
    <h1>Incremental marking</h1>
    <span>{{ result }}</span>
    <button @click="change">Mutate</button>
    <button @click="verify">Verify</button>
    <button @click="rotate">Rotate</button>
    <button @click="count">Count</button>
    <button @click="drop">Drop</button>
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
