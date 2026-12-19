<script setup lang="ts">
import { ref } from "vue";
const day = ref("");
const events: string[] = [];
Object.assign(globalThis, { events });
function note(event: Event) {
  const el = event.target as HTMLInputElement;
  events.push(event.type + "=" + el.value);
}
function pick() {
  (document.getElementById("bounded") as HTMLInputElement).showPicker();
}
</script>
<template>
  <div class="page">
    <input id="us" type="date" lang="en-US" v-model="day" @input="note" @change="note" />
    <p id="echo">{{ day }}</p>
    <input id="gb" type="date" lang="en-GB" />
    <form id="form">
      <input
        id="bounded"
        name="d"
        type="date"
        lang="en-US"
        value="2026-12-15"
        min="2026-12-14"
        max="2026-12-16"
        @input="note"
        @change="note"
        @showpicker="note"
      />
    </form>
    <button id="pick" @click="pick">Choose</button>
    <input id="custom" type="date" @showpicker.prevent="note" />
    <input id="time" type="time" lang="en-GB" step="900" />
    <input id="clock" type="time" lang="en-US" />
    <input id="quebec" type="time" lang="fr-CA" />
    <input id="local" type="datetime-local" />
    <input id="month" type="month" />
    <input id="week" type="week" lang="en-US" />
  </div>
</template>
<style>
.page {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 12px;
}
input,
button {
  width: 240px;
  height: 32px;
}
input::-webkit-calendar-picker-indicator {
  color: #2266cc;
  padding: 4px;
}
</style>
