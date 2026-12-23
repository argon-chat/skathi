<script setup lang="ts">
import { ref } from "vue";
import Card from "./Card.vue";

const springs = [
  { name: "ease-out", timing: "600ms ease-out" },
  { name: "spring()", timing: "600ms spring()" },
  { name: "spring(0.4)", timing: "600ms spring(0.4)" },
  { name: "spring(1 170 8)", timing: "spring(1 170 8)" },
];
const away = ref(false);
</script>

<template>
  <Card title="Springs" api="spring()">
    <div class="lanes" @click="away = !away">
      <div v-for="spring in springs" :key="spring.name" class="lane">
        <span class="label mono">{{ spring.name }}</span>
        <div class="rail">
          <div class="ball" :class="{ away }" :style="{ transition: `transform ${spring.timing}` }" />
        </div>
      </div>
    </div>
    <p class="faint">
      Click, and click again halfway: the springs keep their speed and turn around, ease-out starts over.
    </p>
  </Card>
</template>

<style scoped>
.lanes {
  display: flex;
  flex-direction: column;
  gap: 8px;
  cursor: pointer;
}
.lane {
  display: flex;
  align-items: center;
  gap: 12px;
}
.label {
  width: 120px;
  color: var(--text-muted);
}
.rail {
  width: 400px;
  height: 28px;
  padding: 3px 90px;
  border-radius: 14px;
  background: #00000040;
}
.ball {
  width: 22px;
  height: 22px;
  border-radius: 11px;
  background: linear-gradient(135deg, var(--accent), #b48cff);
}
.ball.away {
  transform: translateX(198px);
}
</style>
