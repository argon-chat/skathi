<script setup lang="ts">
function describeMember(name: string, key: string) {
  const ctor: unknown = Reflect.get(globalThis, name);
  const label = name + "." + key;
  if (typeof ctor !== "function") return label + " missing constructor";
  const global = Object.getOwnPropertyDescriptor(globalThis, name);
  if (global?.value !== ctor || !global.writable || global.enumerable || !global.configurable)
    return label + " unexpected global descriptor " + JSON.stringify(global);
  if (Object.keys(globalThis).includes(name)) return label + " enumerable global";
  const desc = Object.getOwnPropertyDescriptor(ctor.prototype, key);
  if (!desc) return label + " missing property";
  const kind = "value" in desc ? typeof desc.value + " " + desc.writable : typeof desc.get + "/" + typeof desc.set;
  return label + " " + kind + " " + desc.enumerable + " " + desc.configurable;
}

const members = [
  describeMember("Response", "status"),
  describeMember("WebSocket", "send"),
  describeMember("ReadableStream", "locked"),
  describeMember("IDBDatabase", "transaction"),
  describeMember("OffscreenCanvas", "width"),
  describeMember("SubtleCrypto", "digest"),
  describeMember("OfflineAudioContext", "startRendering"),
  describeMember("GPUBuffer", "mapAsync"),
];
</script>

<template>
  <main>
    <p v-for="member in members">{{ member }}</p>
  </main>
</template>
