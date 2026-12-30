<script setup lang="ts">
import { ref, computed } from "vue";
import "./styles.css";

interface Item {
  label: string;
  packed: boolean;
}

const saved = localStorage.getItem("packing");
const items = ref<Item[]>(
  saved
    ? JSON.parse(saved)
    : [
        { label: "Camera body", packed: true },
        { label: "Prime lens", packed: false },
        { label: "Battery", packed: false },
        { label: "Memory card", packed: true },
      ],
);
const total = computed(() => {
  let n = 0;
  for (let i = 0; i < items.value.length; i++) {
    if (items.value[i]!.packed) n++;
  }
  return n;
});

function save() {
  localStorage.setItem("packing", JSON.stringify(items.value));
}
function add(label: string) {
  items.value.push({ label, packed: false });
  save();
}
function toggle(index: number) {
  const item = items.value[index]!;
  item.packed = !item.packed;
  save();
}
function remove(index: number) {
  items.value.splice(index, 1);
  save();
}
function unpack() {
  for (let i = 0; i < items.value.length; i++) items.value[i]!.packed = false;
  save();
}
</script>

<template>
  <main class="page">
    <div class="top">
      <section>
        <span class="overline">FIELD NOTES / 01</span>
        <h1>Camera bag</h1>
      </section>
      <span class="count">{{ total }} / {{ items.length }} packed</span>
    </div>
    <div class="rail">
      <span v-for="(item, i) in items" :key="i" :class="{ block: true, filled: item.packed }" />
    </div>
    <div class="menu">
      <button @click="add('Lens')">+ Lens</button>
      <button @click="add('Battery')">+ Battery</button>
      <button @click="add('Memory card')">+ Card</button>
      <button @click="add('Tripod')">+ Tripod</button>
    </div>
    <section class="list">
      <div v-for="(item, i) in items" :key="i" class="line">
        <button :class="{ mark: true, packed: item.packed }" @click="toggle(i)">
          {{ item.packed ? "Done" : "Pack" }}
        </button>
        <span :class="{ label: true, muted: item.packed }">{{ item.label }}</span>
        <button class="remove" @click="remove(i)">Remove</button>
      </div>
    </section>
    <footer>
      <span v-if="items.length === 0" class="hint">Add gear to start a list.</span>
      <span v-else-if="total === items.length" class="ready">Ready for the shoot.</span>
      <span v-else class="hint">{{ items.length - total }} left to pack</span>
      <button :disabled="total === 0" @click="unpack">Unpack all</button>
    </footer>
  </main>
</template>
