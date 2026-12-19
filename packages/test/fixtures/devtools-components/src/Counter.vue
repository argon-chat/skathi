<script setup lang="ts">
import { ref } from "vue";

const props = defineProps<{ label: string; start: number }>();
const emit = defineEmits<{ bump: [n: number] }>();
const count = ref(props.start);

function inc() {
  count.value++;
  emit("bump", 1);
}
</script>

<template>
  <button class="counter" @click="inc">{{ label }}: {{ count }}</button>
</template>
