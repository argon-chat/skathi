<script setup lang="ts">
import { ref } from "vue";

const probe = ref<Record<string, string>>({ scale: "1" });
const shown = ref(true);
Object.assign(globalThis, {
  counted: null,
  set: (attributes: Record<string, string>) => (probe.value = { ...probe.value, ...attributes }),
  show: (on: boolean) => (shown.value = on),
});
const count = (event: Event) => Object.assign(globalThis, { counted: (event as CustomEvent).detail });
</script>

<template>
  <picture-probe v-if="shown" class="probe" v-bind="probe" @counted="count" />
</template>

<style scoped>
.probe {
  display: block;
  width: 600px;
  height: 300px;
  font:
    13px "Segoe UI",
    "SF Pro Text",
    sans-serif;
}
</style>
