<script setup lang="ts">
import {
  SkContextMenu,
  SkKbd,
  SkMenuItem,
  SkMenuSeparator,
  SkSubmenu,
  type SkContextMenuHandle,
} from "@skathi-native/runtime";
import { ref, useTemplateRef } from "vue";

const FILES = [
  { name: "Release notes.md", folder: "Drafts", hue: "var(--lilac)" },
  { name: "Cover artwork.png", folder: "Drafts", hue: "var(--pink)" },
  { name: "App icon.svg", folder: "Review", hue: "var(--blue)" },
  { name: "Launch video.mp4", folder: "Archive", hue: "var(--lilac)" },
];

const menu = useTemplateRef<SkContextMenuHandle<string>>("menu");
const toast = ref("");
const shown = ref(false);
let timer: ReturnType<typeof setTimeout> | undefined;

function done(text: string) {
  toast.value = text;
  shown.value = true;
  clearTimeout(timer);
  timer = setTimeout(() => (shown.value = false), 1800);
}

// The recorder's synthetic mouse has no right button: it opens the menu with the event a right click sends.
Object.assign(globalThis, {
  __menu: {
    openAt(x: number, y: number, row: number) {
      const el = document.querySelector(`[data-demo=row-${row}]`);
      if (!el) return "no row";
      el.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: x, clientY: y }),
      );
      return "ok";
    },
  },
});
</script>

<template>
  <div class="page">
    <div class="head">
      <span class="tag">SkContextMenu</span>
      <span class="tag">SkSubmenu</span>
      <p>Menus in native popups, with submenus and the keyboard.</p>
    </div>
    <div class="stage">
      <div class="card files">
        <div class="title">Files</div>
        <div
          v-for="(file, i) in FILES"
          :key="file.name"
          class="row"
          :data-demo="`row-${i}`"
          @contextmenu.prevent="menu?.open($event, file.name)"
        >
          <span class="icon" :style="{ background: file.hue }" />
          <span class="name">{{ file.name }}</span>
          <span class="folder">{{ file.folder }}</span>
          <button
            type="button"
            class="more"
            :data-demo="`more-${i}`"
            aria-label="More"
            @click="menu?.open($event.currentTarget as Element, file.name)"
          >
            <svg width="16" height="16" viewBox="0 0 16 16">
              <circle cx="3" cy="8" r="1.4" fill="currentColor" />
              <circle cx="8" cy="8" r="1.4" fill="currentColor" />
              <circle cx="13" cy="8" r="1.4" fill="currentColor" />
            </svg>
          </button>
        </div>
      </div>
      <div class="toast" :class="{ shown }">{{ toast }}</div>
    </div>
    <SkContextMenu ref="menu" v-slot="{ context: file }" aria-label="File actions">
      <SkMenuItem @select="done(`Opened ${file}`)">Open <SkKbd keys="Mod+O" variant="plain" /></SkMenuItem>
      <SkMenuItem disabled>Rename</SkMenuItem>
      <SkMenuSeparator />
      <SkSubmenu label="Move to">
        <SkMenuItem @select="done(`Moved ${file} to Drafts`)">Drafts</SkMenuItem>
        <SkMenuItem @select="done(`Moved ${file} to Review`)">Review</SkMenuItem>
        <SkMenuItem @select="done(`Moved ${file} to Archive`)">Archive</SkMenuItem>
      </SkSubmenu>
      <SkMenuItem @select="done(`Copied ${file}`)">
        Copy file name <SkKbd keys="Mod+Shift+C" variant="plain" />
      </SkMenuItem>
    </SkContextMenu>
  </div>
</template>

<style scoped>
.head .tag {
  font-size: 13px;
}
.stage {
  flex: 1;
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
}
.files {
  width: 560px;
  padding: 22px 18px 14px;
  display: flex;
  flex-direction: column;
}
.title {
  padding: 0 12px 10px;
  font-family: var(--font-display);
  font-size: 20px;
  font-weight: 600;
}
.row {
  display: flex;
  align-items: center;
  gap: 14px;
  height: 52px;
  padding: 0 8px 0 12px;
  border-radius: 10px;
}
.row:hover {
  background: #ffffff0d;
}
.row + .row {
  border-top: 1px solid var(--border);
}
.icon {
  width: 26px;
  height: 30px;
  border-radius: 6px;
  opacity: 0.85;
}
.name {
  flex: 1;
  font-size: 15px;
}
.folder {
  padding: 3px 10px;
  border-radius: 7px;
  background: #ffffff0f;
  color: var(--muted);
  font-size: 13px;
}
.more {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  border: 0;
  border-radius: 9px;
  background: transparent;
  color: var(--muted);
}
.more:hover {
  background: #ffffff14;
  color: var(--text);
}
.toast {
  position: absolute;
  bottom: 24px;
  padding: 10px 18px;
  border-radius: 12px;
  background: var(--surface-hover);
  border: 1px solid var(--border-strong);
  font-size: 14px;
  opacity: 0;
  transform: translateY(8px);
  transition:
    opacity 220ms ease,
    transform 220ms ease;
}
.toast.shown {
  opacity: 1;
  transform: none;
}
</style>
