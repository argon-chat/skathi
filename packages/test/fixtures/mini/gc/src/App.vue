<script setup lang="ts">
import { ref } from "vue";

interface NodeState {
  self: NodeState | null;
  target: EventTarget;
  url: URL;
  params: URLSearchParams;
  bytes: Uint8Array;
  hits: number;
}
const roots = ref<NodeState[]>([]);
const result = ref("Ready");
const epoch = ref(0);

function make(seed: number) {
  const url = new URL("https://demo.test/graph?n=0");
  const x: NodeState = {
    self: null,
    target: new EventTarget(),
    url,
    params: url.searchParams,
    bytes: new Uint8Array(new ArrayBuffer(4096)),
    hits: 0,
  };
  x.self = x;
  x.bytes[4095] = seed;
  x.target.addEventListener("probe", () => {
    x.params.set("n", String(x.bytes[4095]));
    x.hits++;
  });
  return x;
}

function verify(x: NodeState, seed: number) {
  x.target.dispatchEvent(new Event("probe"));
  return (
    x.self === x &&
    x.params === x.url.searchParams &&
    x.url.search === "?n=" + seed &&
    x.bytes[4095] === seed &&
    x.hits === 1
  );
}

async function hold() {
  const id = ++epoch.value;
  roots.value = [];
  for (let i = 0; i < 12; i++) roots.value.push(make(id + i));
  const pending = make(id + 100);
  const bytes = new Uint8Array(pending.bytes.buffer);
  const check = () => verify(pending, id + 100);
  result.value = "Waiting " + id;
  const timer = await new Promise<number>((resolve) => {
    setTimeout(() => resolve(bytes[4095]!), 80);
  });
  let ok = timer === id + 100 && check();
  for (let i = 0; i < roots.value.length; i++) {
    if (!verify(roots.value[i]!, id + i)) ok = false;
  }
  result.value = (ok && roots.value.length === 12 ? "Alive " : "Corrupted ") + id;
}
function churn() {
  let total = 0;
  for (let i = 0; i < 32; i++) {
    const node = make(i);
    if (verify(node, i)) total++;
  }
  if (total !== 32) throw "Invalid transient graph";
}
function release() {
  roots.value = [];
  result.value = "Released " + epoch.value;
}
</script>
<template>
  <main>
    <h1>GC liveness</h1>
    <span>{{ result }}</span>
    <button @click="hold">Hold</button>
    <button @click="churn">Churn</button>
    <button @click="release">Release</button>
  </main>
</template>
<style>
main {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 24px;
  height: 100%;
  background: #13202c;
  color: #f1f8f6;
}
button {
  height: 42px;
  background: #254056;
  color: #f1f8f6;
  border-radius: 8px;
}
</style>
