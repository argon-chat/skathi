<script setup lang="ts">
import { ref, watch } from "vue";
import { appWindow } from "skathi:app";

const key = "pinned-note.text";
const text = ref(localStorage.getItem(key) ?? "");
watch(text, (value) => localStorage.setItem(key, value));

function togglePin() {
  appWindow.alwaysOnTop = !appWindow.alwaysOnTop;
}
</script>

<template>
  <main class="note">
    <header>
      <h1>随手记</h1>
      <button @click="togglePin">{{ appWindow.alwaysOnTop ? "取消置顶" : "置顶" }}</button>
    </header>
    <textarea v-model="text" placeholder="记下接下来要做的事…" />
  </main>
</template>

<style scoped>
.note {
  display: flex;
  flex-direction: column;
  height: 100%;
  padding: 20px;
  gap: 16px;
  background: #fff6cf;
  color: #38291c;
}
header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
h1 {
  margin: 0;
  font-size: 22px;
}
button {
  padding: 7px 14px;
  border-radius: 8px;
  background: #493627;
  color: #fff6cf;
}
textarea {
  flex: 1;
  padding: 14px;
  font-size: 17px;
  color: #38291c;
  background: #fffdf3;
  border-radius: 10px;
}
</style>
