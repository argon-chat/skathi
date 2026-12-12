<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { app } from "skathi:app";
import { add, on, read, verify } from "native:counter";

const value = ref(read());
const time = ref("");
const error = ref("");
const stopCount = on("changed", (next) => (value.value = next));
const stopClock = on("time", (next) => (time.value = next));
onUnmounted(() => {
  stopCount();
  stopClock();
});

async function increment() {
  try {
    await add(1);
    error.value = "";
  } catch (reason) {
    error.value = String(reason);
  }
}

onMounted(async () => {
  if (!verify()) return;
  const changed = new Promise<number>((resolve) => on("changed", resolve));
  try {
    if (read() !== 0 || (await add(2)) !== 2 || (await changed) !== 2) throw new Error("Unexpected counter value");
    const rejected = await add(-1).then(
      () => false,
      () => true,
    );
    app.quit({ exitCode: rejected && read() === 2 ? 42 : 1 });
  } catch (reason) {
    console.error(reason);
    app.quit({ exitCode: 1 });
  }
});
</script>

<template>
  <div class="page">
    <span>{{ time }}</span>
    <span class="value">{{ value }}</span>
    <button @click="increment">Add one</button>
    <span v-if="error">{{ error }}</span>
  </div>
</template>

<style>
.page {
  flex: 1;
  justify-content: center;
  align-items: center;
  gap: 16px;
  background-color: #121b26;
  color: #e7f2ff;
}
.value {
  font-size: 64px;
}
button {
  padding: 10px 24px;
  border-radius: 8px;
  color: #10203a;
  background-color: #9cdeef;
}
</style>
