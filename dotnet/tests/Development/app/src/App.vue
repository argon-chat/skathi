<script setup lang="ts">
import { render as report } from "native:live";
import { app } from "skathi:app";

const instance = Math.random().toString(36);
function label(text: string): string {
  if (text === "after") setTimeout(() => app.quit(), 50);
  return report(text, instance);
}
</script>

<template>
  <div>{{ label("before") }}</div>
</template>
