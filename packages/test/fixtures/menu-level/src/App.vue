<script setup lang="ts">
import { ref, useTemplateRef } from "vue";
import {
  SkContextMenu,
  SkMenuItem,
  SkSubmenu,
  SkWindow,
  type SkContextMenuHandle,
  type SkSubmenuHandle,
} from "@skathi-native/runtime";
import Levels from "./Levels.vue";

const events: string[] = [];
const shown = ref(true);
const detached = ref(false);
const last = ref("");
const locked = ref(false);
const levels = useTemplateRef<InstanceType<typeof Levels>>("levels");
const menu = useTemplateRef<SkContextMenuHandle>("menu");
const submenu = useTemplateRef<SkSubmenuHandle>("submenu");
Object.assign(globalThis, {
  takeEvents: () => events.splice(0).join(", "),
  openTop: (x: number, y: number, context: string) => levels.value?.openTop(x, y, context),
  openTopWithSpeed: () => levels.value?.openTopWithSpeed(),
  openAll: (selector: string) => {
    const owner = document.querySelector(selector);
    if (owner) void levels.value?.openAll(owner);
  },
  showDetached: (value: boolean) => (detached.value = value),
  levelState: () => levels.value?.levelState(),
  showLevels: (value: boolean) => (shown.value = value),
  openMenu: () => menu.value?.open({ x: 12, y: 40 }),
  closeMenu: () => menu.value?.close(),
  openSubmenu: (keyboard: boolean) => submenu.value?.open({ keyboard }),
  closeSubmenu: () => submenu.value?.close(),
  lockSubmenu: (value: boolean) => (locked.value = value),
});
</script>

<template>
  <output>{{ last }}</output>
  <Levels v-if="shown" ref="levels" :events="events" @select="last = $event" />
  <SkWindow v-if="detached" title="Detached" :bounds="{ width: 250, height: 140 }">
    <div id="detached">Detached</div>
  </SkWindow>
  <SkContextMenu ref="menu" aria-label="File" @close="events.push('menu ' + $event)">
    <SkMenuItem>Open</SkMenuItem>
    <SkSubmenu
      ref="submenu"
      label="Copy"
      :disabled="locked"
      @open="events.push('copy open')"
      @close="events.push('copy ' + $event)"
    >
      <SkMenuItem>Name</SkMenuItem>
    </SkSubmenu>
  </SkContextMenu>
</template>
