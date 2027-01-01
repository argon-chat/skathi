<script setup lang="ts">
import { onMounted, ref } from "vue";
import { probe } from "./probe";

const invoice = ref([6, 8, 7]);
onMounted(() =>
  probe(
    "invoice",
    invoice.value.reduce((sum, price) => sum + price, 0),
  ),
);
</script>

<template>
  <main>
    <p v-for="(price, index) in invoice" :key="index">{{ price }}</p>
  </main>
</template>
