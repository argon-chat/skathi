<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import Counter from "./Counter.vue";
import { useCart } from "./cart";

const cart = useCart();
const clicks = ref(0);
const doubled = computed(() => clicks.value * 2);
const dark = matchMedia("(prefers-color-scheme: dark)");
const reduce = matchMedia("(prefers-reduced-motion: reduce)");
const media = ref({ dark: dark.matches, reduce: reduce.matches });
const read = () => {
  media.value = { dark: dark.matches, reduce: reduce.matches };
};
dark.addEventListener("change", read);
reduce.addEventListener("change", read);
onBeforeUnmount(() => {
  dark.removeEventListener("change", read);
  reduce.removeEventListener("change", read);
});

function onBump(n: number) {
  clicks.value += n;
}
</script>

<template>
  <main class="app">
    <h1 class="title">Devtools fixture</h1>
    <Counter label="Apples" :start="3" @bump="onBump" />
    <p class="clicks">clicks {{ clicks }}, doubled {{ doubled }}</p>
    <p class="total">cart {{ cart.items }} × {{ cart.price }} = {{ cart.total }}</p>
    <div class="probe">probe</div>
    <input class="check" type="checkbox" />
    <p class="legacy">legacy</p>
    <p class="media">{{ media.dark ? "dark" : "light" }} {{ media.reduce ? "reduce" : "motion" }}</p>
  </main>
</template>

<style>
.probe {
  width: 80px;
  height: 30px;
  background-color: rgb(10, 20, 30);
}
.probe:hover {
  background-color: rgb(200, 30, 40);
  margin-left: 9px;
}
.check:checked {
  margin-left: 13px;
}
.legacy {
  float: left;
}
</style>
