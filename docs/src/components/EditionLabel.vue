<script setup lang="ts">
import { computed } from "vue";
import { editionText, editions as all, type Edition } from "../data/editions";

const props = withDefaults(defineProps<{ editions: readonly Edition[]; size?: "flag" | "badge" }>(), {
  size: "flag",
});
const names = computed(() => props.editions.map((id) => all[id].label).join(" and "));
</script>

<template>
  <component
    :is="size === 'badge' ? 'a' : 'span'"
    class="edition-label"
    :class="`edition-label-${size}`"
    :href="size === 'badge' ? '/guides/editions/' : undefined"
    :title="`In the ${names} edition${editions.length > 1 ? 's' : ''} of Skathi`"
    ><svg
      v-if="size === 'badge'"
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="4.5" width="18" height="12" rx="2" />
      <path d="M8.5 20h7M12 16.5V20" /></svg
    >{{ editionText(editions) }}</component
  >
</template>
