<script setup lang="ts">
import { ref } from "vue";
import { SkWindow } from "@skathi-native/runtime";
import { closed, fail, handle, outer, queue, repeat, survive } from "./logic";

const second = ref(false);

function close(): void {
  second.value = false;
  closed();
}
</script>

<template>
  <main>
    <button class="handle" @click="handle(3)">Handle</button>
    <button class="outer" @click="outer()">Load</button>
    <button class="fail" @click="fail()">Fail</button>
    <button class="survive" @click="survive()">Survive</button>
    <button class="repeat" @click="repeat()">Repeat</button>
    <button class="queue" @click="queue()">Queue</button>
    <button class="open" @click="second = true">Open</button>
    <SkWindow v-if="second" title="Second (fixture)" :bounds="{ width: 260, height: 140 }" @close="close">
      <button class="inside" @click="handle(30)">Handle here</button>
    </SkWindow>
  </main>
</template>

<style scoped>
main {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  padding: 16px;
}
</style>
