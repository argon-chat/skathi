<script setup lang="ts">
import { onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import Card from "../components/Card.vue";
import Page from "../components/Page.vue";
import { everyFrame } from "../engine";
import type { JuliaJob, JuliaReply } from "../workers/julia.worker";
import { countPrimes, type PrimesResult } from "../workers/primes";

const LIMIT = 60_000_000;
const failure = (event: Event) => ("message" in event ? String(event.message) : "The worker failed");

const longestFrame = ref(0);
const running = ref<"" | "worker" | "page">("");
const result = ref("");
let primes: Worker<number, PrimesResult> | null = null;
let last = 0;
const stopMeter = everyFrame((time) => {
  if (last && running.value) longestFrame.value = Math.max(longestFrame.value, time - last);
  last = time;
});

const report = (where: string, r: PrimesResult) =>
  `${r.count.toLocaleString()} primes below ${LIMIT.toLocaleString()} ${where} in ${Math.round(r.ms)} ms`;

function inWorker() {
  longestFrame.value = 0;
  running.value = "worker";
  result.value = "";
  primes = new Worker<number, PrimesResult>(new URL("../workers/primes.worker.ts", import.meta.url), {
    type: "module",
    name: "primes",
  });
  primes.onmessage = (event) => {
    result.value = report("in a worker", event.data);
    stopPrimes();
  };
  primes.onerror = (event) => {
    result.value = failure(event);
    stopPrimes();
  };
  primes.postMessage(LIMIT);
}

function onPage() {
  longestFrame.value = 0;
  running.value = "page";
  result.value = "";
  // Two frames, so that the button's pressed state paints before the page stops answering.
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      result.value = report("on the page", countPrimes(LIMIT));
      requestAnimationFrame(() => (running.value = ""));
    }),
  );
}

function stopPrimes() {
  primes?.terminate();
  primes = null;
  running.value = "";
}

function cancel() {
  stopPrimes();
  result.value = "Terminated in the middle of its loop";
}

const WIDTH = 640;
const HEIGHT = 240;
const canvas = shallowRef<HTMLCanvasElement | null>(null);
const angle = ref(118);
const limit = ref(240);
const gpuStatus = ref("");
const adapterName = ref("");
let julia: Worker<JuliaJob, JuliaReply> | null = null;
let busy = false;
let queued = false;

function draw() {
  if (!julia) return;
  if (busy) {
    queued = true;
    return;
  }
  busy = true;
  const turn = (angle.value / 180) * Math.PI;
  julia.postMessage({
    width: WIDTH,
    height: HEIGHT,
    limit: limit.value,
    seed: [0.7885 * Math.cos(turn), 0.7885 * Math.sin(turn)],
  });
}

onMounted(() => {
  julia = new Worker<JuliaJob, JuliaReply>(new URL("../workers/julia.worker.ts", import.meta.url), {
    type: "module",
    name: "julia",
  });
  julia.onmessage = (event) => {
    busy = false;
    const reply = event.data;
    if ("failed" in reply) {
      gpuStatus.value = reply.failed;
      return;
    }
    adapterName.value = reply.adapter;
    gpuStatus.value = `${reply.width}×${reply.height} in ${reply.ms.toFixed(1)} ms, on the worker's own device`;
    const context = canvas.value?.getContext("2d");
    if (context) {
      const image = context.createImageData(reply.width, reply.height);
      image.data.set(new Uint8Array(reply.pixels));
      context.putImageData(image, 0, 0);
    }
    if (queued) {
      queued = false;
      draw();
    }
  };
  julia.onerror = (event) => (gpuStatus.value = failure(event));
  draw();
});
watch([angle, limit], draw);

onUnmounted(() => {
  stopMeter();
  primes?.terminate();
  julia?.terminate();
});
</script>

<template>
  <Page
    title="Workers"
    lead="A Worker is a thread with a JavaScript engine of its own. Heavy work runs there, and the page keeps its frames."
  >
    <Card title="Off the UI thread" api="new Worker()">
      <div class="row">
        <span class="spinner" aria-hidden="true" />
        <button class="btn primary" :disabled="!!running" @click="inWorker">Count primes in a worker</button>
        <button class="btn" :disabled="!!running" @click="onPage">Count on the page</button>
        <button class="btn" :disabled="running !== 'worker'" @click="cancel">Terminate</button>
      </div>
      <div class="row">
        <span class="badge" :class="{ on: running === 'worker', stuck: running === 'page' }">
          {{ running === "worker" ? "Worker running" : running === "page" ? "Page busy" : "Idle" }}
        </span>
        <span class="faint mono">Longest frame while counting: {{ Math.round(longestFrame) }} ms</span>
      </div>
      <output class="muted" role="status">{{ result }}</output>
      <p class="faint">
        The same function both ways. In a worker the spinner never skips; on the page it stops until the count is done.
      </p>
    </Card>

    <Card title="Compute shader in a worker" :api="adapterName || 'navigator.gpu · skathi:gpu'">
      <canvas ref="canvas" class="canvas" :width="WIDTH" :height="HEIGHT" />
      <div class="row controls">
        <label class="control">
          Seed
          <input v-model.number="angle" type="range" min="0" max="360" step="1" aria-label="Seed angle" />
        </label>
        <label class="control">
          Detail
          <input v-model.number="limit" type="range" min="32" max="600" step="8" aria-label="Iterations" />
        </label>
      </div>
      <output class="faint mono" role="status">{{ gpuStatus }}</output>
      <p class="faint">
        A Slang compute kernel, imported by the worker and run on a GPU device the worker asked for. The pixels come
        back in a transferred ArrayBuffer.
      </p>
    </Card>
  </Page>
</template>

<style scoped>
.spinner {
  width: 22px;
  height: 22px;
  border-radius: 50%;
  border: 3px solid var(--line-strong);
  border-top-color: var(--accent);
  animation: turn 0.8s linear infinite;
}
@keyframes turn {
  to {
    transform: rotate(360deg);
  }
}
.badge {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 12px;
  border: 1px solid var(--line-strong);
  color: var(--text-faint);
}
.badge.on {
  color: var(--text);
  border-color: var(--accent);
  background: var(--accent-soft);
}
.badge.stuck {
  color: var(--text);
  border-color: #f07a9a;
}
.canvas {
  width: 100%;
  max-width: 640px;
  aspect-ratio: 8 / 3;
  border-radius: 10px;
  background: #08080f;
}
.controls {
  gap: 20px;
}
.control {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 13px;
  color: var(--text-muted);
}
</style>
