<script setup lang="ts">
import { onBeforeUnmount, ref, useTemplateRef } from "vue";
import { SkContextMenu, SkMenuItem, type SkContextMenuHandle } from "@skathi-native/runtime";

const menu = useTemplateRef<SkContextMenuHandle<string>>("menu");
const dense = matchMedia("(min-resolution: 2.5dppx)");
const seen = ref("");
const read = () => {
  seen.value = `${devicePixelRatio} ${dense.matches ? "dense" : "plain"}`;
};
read();
addEventListener("resize", read);
dense.addEventListener("change", read);
onBeforeUnmount(() => {
  removeEventListener("resize", read);
  dense.removeEventListener("change", read);
});

const presses = ref(0);
const tint = ref(false);
const pushed = ref(false);
Object.assign(globalThis, {
  setTint: (on: boolean) => (tint.value = on),
  setPushed: (on: boolean) => (pushed.value = on),
});
</script>

<template>
  <main class="app">
    <p class="ratio">{{ seen }}</p>
    <div class="square" :class="{ tint }" />
    <div v-if="pushed" class="spacer" />
    <button class="press" @click="presses++" @contextmenu.prevent="menu?.open($event, 'press')">
      Pressed {{ presses }}
    </button>
    <div class="glass-row">
      <div class="glass">Backdrop</div>
    </div>
    <div class="group"><span class="a" /><span class="b" /></div>
    <SkContextMenu ref="menu">
      <SkMenuItem>First</SkMenuItem>
      <SkMenuItem>Second</SkMenuItem>
    </SkContextMenu>
  </main>
</template>

<style>
.app {
  padding: 20px;
  height: 100vh;
  background-color: rgb(250, 250, 250);
  color: rgb(20, 20, 20);
}
.ratio {
  width: 200px;
}
@media (min-resolution: 2.5dppx) {
  .ratio {
    width: 300px;
  }
}
.square {
  width: 60px;
  height: 40px;
  background-color: rgb(0, 90, 200);
}
.square.tint {
  background-color: rgb(200, 60, 0);
}
.spacer {
  height: 50px;
}
.press {
  width: 160px;
  height: 32px;
  margin-top: 12px;
}
.glass-row {
  width: 220px;
  margin-top: 16px;
  padding: 10px;
  background-image: linear-gradient(90deg, rgb(255, 180, 0), rgb(120, 0, 200));
}
.glass {
  width: 120px;
  height: 40px;
  backdrop-filter: blur(6px);
  background-color: rgba(255, 255, 255, 0.3);
}
.group {
  position: relative;
  width: 100px;
  height: 50px;
  margin-top: 16px;
  opacity: 0.6;
}
.group > span {
  position: absolute;
  width: 60px;
  height: 40px;
}
.a {
  background-color: rgb(200, 0, 0);
}
.b {
  left: 30px;
  top: 10px;
  background-color: rgb(0, 140, 60);
}
</style>
