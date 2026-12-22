<script setup lang="ts">
import { report, sum } from "./orders";

function check() {
  try {
    sum();
  } catch (e) {
    console.error(e);
  }
}
</script>

<template>
  <main>
    <button class="report" @click="report()">Report</button>
    <button class="check" @click="check()">Check</button>
  </main>
</template>
