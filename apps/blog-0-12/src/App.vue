<script setup lang="ts">
import { onBeforeUnmount, onMounted, reactive, ref, toRaw, useTemplateRef } from "vue";
import { Tracer, Unsupported, type Settings } from "./tracer";

type View = "split" | "traced" | "plain";

const LABELS = { shadows: "Soft shadows", reflections: "Reflections", gi: "Bounced light", moving: "Motion" };

const canvas = useTemplateRef<HTMLCanvasElement>("canvas");
const error = ref("");
const view = ref<View>("split");
const settings = reactive<Settings>({
  shadows: true,
  reflections: true,
  gi: true,
  bounces: 4,
  split: 0.5,
  moving: false,
});
const stats = reactive({ fps: 0, gpu: 0, samples: 0 });
const dragging = ref(false);

let tracer: Tracer | null = null;
let raf = 0;
let last = 0;
let frames = 0;
let statsAt = 0;

function tick(now: number) {
  raf = requestAnimationFrame(tick);
  const t = tracer;
  if (!t) return;
  const scale = devicePixelRatio || 1;
  const w = Math.round(innerWidth * scale);
  const h = Math.round(innerHeight * scale);
  if (t.canvas.width !== w || t.canvas.height !== h) {
    t.canvas.width = w;
    t.canvas.height = h;
  }
  const split = view.value === "split" ? settings.split : view.value === "plain" ? 1 : 0;
  if (!t.frame({ ...toRaw(settings), split }, last ? Math.min(0.1, (now - last) / 1000) : 0)) return;
  last = now;
  frames++;
  if (now - statsAt > 500) {
    stats.fps = (frames * 1000) / (now - statsAt);
    stats.gpu = t.timer.last?.total ?? 0;
    stats.samples = t.perPixel;
    frames = 0;
    statsAt = now;
  }
}

function drag(e: PointerEvent) {
  if (e.type === "pointerdown") {
    e.preventDefault();
    dragging.value = true;
    if (e.currentTarget instanceof HTMLElement) e.currentTarget.setPointerCapture(e.pointerId);
  }
  if (dragging.value) settings.split = Math.min(0.98, Math.max(0.02, e.clientX / innerWidth));
}

function bounce(by: number) {
  settings.bounces = Math.min(8, Math.max(1, settings.bounces + by));
}

onMounted(async () => {
  const c = canvas.value;
  if (!c) return;
  try {
    tracer = await Tracer.create(c);
  } catch (e) {
    error.value =
      e instanceof Unsupported ? e.message : `Could not start: ${e instanceof Error ? e.message : String(e)}`;
    return;
  }
  raf = requestAnimationFrame(tick);
  Object.assign(globalThis, {
    __shots: {
      set(next: Partial<Settings> & { view?: View; time?: number }) {
        const { view: v, time, ...rest } = next;
        if (v) view.value = v;
        if (time !== undefined && tracer) tracer.time = time;
        Object.assign(settings, rest);
        return "ok";
      },
      state: () => JSON.stringify({ ...stats, time: tracer?.time ?? 0 }),
    },
  });
});

onBeforeUnmount(() => {
  cancelAnimationFrame(raf);
  tracer?.destroy();
  tracer = null;
});
</script>

<template>
  <main>
    <canvas ref="canvas" />
    <p v-if="error" class="unsupported">{{ error }}</p>
    <template v-else>
      <div
        v-if="view === 'split'"
        class="split"
        :class="{ dragging }"
        :style="{ left: settings.split * 100 + '%' }"
        data-demo="split"
        @pointerdown="drag"
        @pointermove="drag"
        @pointerup="dragging = false"
      >
        <span class="tag left">Plain</span>
        <span class="tag right">Ray traced</span>
        <span class="knob">
          <svg width="18" height="18" viewBox="0 0 18 18" aria-hidden="true">
            <path d="M7 4 2 9l5 5M11 4l5 5-5 5" />
          </svg>
        </span>
      </div>

      <aside class="panel">
        <header>
          <strong>Ray tracing</strong>
          <span class="readout">
            <b>{{ stats.fps.toFixed(0) }}</b> fps · <b>{{ stats.gpu.toFixed(1) }}</b> ms GPU
          </span>
        </header>
        <div class="segments" role="radiogroup" aria-label="View">
          <button
            v-for="v in ['plain', 'split', 'traced'] as const"
            :key="v"
            :class="{ on: view === v }"
            :data-demo="'view-' + v"
            @click="view = v"
          >
            {{ v === "plain" ? "Plain" : v === "split" ? "Split" : "Traced" }}
          </button>
        </div>
        <div class="row">
          <span>Bounces</span>
          <span class="stepper">
            <button aria-label="Fewer bounces" data-demo="fewer" @click="bounce(-1)">−</button>
            <output>{{ settings.bounces }}</output>
            <button aria-label="More bounces" data-demo="more" @click="bounce(1)">+</button>
          </span>
        </div>
        <button
          v-for="key in ['shadows', 'reflections', 'gi', 'moving'] as const"
          :key="key"
          class="row"
          role="switch"
          :aria-checked="settings[key]"
          :data-demo="key"
          @click="settings[key] = !settings[key]"
        >
          <span>{{ LABELS[key] }}</span>
          <span class="switch" :class="{ on: settings[key] }"><span /></span>
        </button>
        <footer>{{ stats.samples.toLocaleString("en-US") }} samples a pixel</footer>
      </aside>
    </template>
  </main>
</template>

<style>
html,
body {
  margin: 0;
  background: transparent;
  color: #f2eef7;
  font: 13px/1.4 system-ui;
}
main {
  position: fixed;
  inset: 0;
  overflow: hidden;
  user-select: none;
}
canvas {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
}
.unsupported {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  margin: 0;
  color: rgb(255 255 255 / 0.75);
  font-size: 15px;
}

.split {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 32px;
  margin-left: -16px;
  cursor: ew-resize;
}
.split::before {
  content: "";
  position: absolute;
  top: 0;
  bottom: 0;
  left: 15px;
  width: 2px;
  background: rgb(255 255 255 / 0.85);
  box-shadow: 0 0 12px rgb(0 0 0 / 0.35);
}
.knob {
  position: absolute;
  top: 50%;
  left: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 38px;
  height: 38px;
  margin: -19px 0 0 -19px;
  border-radius: 50%;
  background: #f7f4fb;
  box-shadow: 0 4px 16px rgb(0 0 0 / 0.35);
  transition: transform 160ms ease;
}
.dragging .knob {
  transform: scale(1.1);
}
.knob path {
  fill: none;
  stroke: #4b3a63;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.tag {
  position: absolute;
  bottom: 16px;
  padding: 4px 10px;
  border-radius: 999px;
  background: rgb(20 16 28 / 0.55);
  backdrop-filter: blur(12px);
  color: #fff;
  font-size: 12px;
  font-weight: 600;
  white-space: nowrap;
}
.tag.left {
  right: 28px;
}
.tag.right {
  left: 28px;
}

.panel {
  position: absolute;
  top: 16px;
  right: 16px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 232px;
  padding: 14px;
  box-sizing: border-box;
  border: 1px solid rgb(255 255 255 / 0.12);
  border-radius: 14px;
  background: rgb(22 18 30 / 0.62);
  backdrop-filter: blur(20px);
  box-shadow: 0 10px 30px rgb(0 0 0 / 0.3);
}
.panel header {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-bottom: 2px;
}
.panel header strong {
  font-size: 14px;
}
.readout,
.panel footer {
  color: rgb(255 255 255 / 0.6);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.readout b {
  color: #fff;
  font-weight: 600;
}
.segments {
  display: flex;
  padding: 2px;
  border-radius: 8px;
  background: rgb(255 255 255 / 0.08);
}
.segments button {
  flex: 1;
  padding: 4px 0;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: rgb(255 255 255 / 0.7);
  font: inherit;
  font-size: 12px;
}
.segments button.on {
  background: #b9a2ff;
  color: #1c1428;
  font-weight: 600;
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 26px;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
}
.switch {
  position: relative;
  width: 32px;
  height: 18px;
  border-radius: 9px;
  background: rgb(255 255 255 / 0.18);
  transition: background-color 160ms ease;
}
.switch span {
  position: absolute;
  top: 2px;
  left: 2px;
  width: 14px;
  height: 14px;
  border-radius: 50%;
  background: #fff;
  transition: transform 160ms ease;
}
.switch.on {
  background: #b9a2ff;
}
.switch.on span {
  transform: translateX(14px);
}
.stepper {
  display: flex;
  align-items: center;
  gap: 6px;
}
.stepper button {
  width: 22px;
  height: 22px;
  padding: 0;
  border: 0;
  border-radius: 6px;
  background: rgb(255 255 255 / 0.1);
  color: #fff;
  font: inherit;
  font-size: 14px;
  line-height: 22px;
}
.stepper output {
  min-width: 14px;
  text-align: center;
  font-variant-numeric: tabular-nums;
  font-weight: 600;
}
.panel footer {
  padding-top: 6px;
  border-top: 1px solid rgb(255 255 255 / 0.08);
}
</style>
