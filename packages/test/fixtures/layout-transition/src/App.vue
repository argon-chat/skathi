<script setup lang="ts">
import { ref } from "vue";
import "./page.css";

const rows = ref(["a", "b", "c", "d", "e"]);
const cells = ref(["p", "q", "r", "s", "t"]);
Object.assign(globalThis, { rows, cells });
</script>

<template>
  <div class="page">
    <div class="list">
      <div v-for="row in rows" :id="`row-${row}`" :key="row" class="row">{{ row }}</div>
    </div>
    <div id="nest" class="nest">
      <div class="spacer" />
      <div id="outer" class="outer"><div id="inner" class="inner" /></div>
    </div>
    <div id="port" class="port">
      <div v-for="cell in cells" :id="`cell-${cell}`" :key="cell" class="cell">{{ cell }}</div>
    </div>
    <div id="port-far" class="port far" />
    <div id="card" class="card"><div id="label" class="label">two words</div></div>
    <div id="ball" class="ball" />
    <div id="pusher" class="pusher">
      <div id="above" class="above" />
      <div id="pushed" class="pushed" />
    </div>
    <div id="edge" class="edge" />
  </div>
</template>
