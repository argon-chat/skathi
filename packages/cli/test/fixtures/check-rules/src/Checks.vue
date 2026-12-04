<template>
  <div>{{ label }}</div>
</template>

<script setup lang="ts">
const names = new Map<number, string>();
const label = names.get(1)! as unknown as string;
</script>
