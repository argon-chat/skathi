<script setup lang="ts">
import { ref, computed } from "vue";
import { Pattern } from "./pattern";

const pattern = new Pattern();
const tempo = ref(112);
const playing = ref(false);
const position = ref(-1);
const notes = computed(() => pattern.sounding());
const strong = computed(() => pattern.accents());
let timer = 0;
let audio: AudioContext | null = null;

function beat() {
  position.value = (position.value + 1) % pattern.levels.length;
  const level = pattern.levels[position.value];
  if (!level || !audio) return;
  const t = audio.currentTime;
  const voice = audio.createOscillator();
  const volume = audio.createGain();
  voice.frequency.value = level === 2 ? 1046 : 660;
  volume.gain.setValueAtTime(level === 2 ? 0.12 : 0.065, t);
  volume.gain.exponentialRampToValueAtTime(0.001, t + 0.07);
  voice.connect(volume);
  volume.connect(audio.destination);
  voice.start(t);
  voice.stop(t + 0.08);
}

function adjust(delta: number) {
  tempo.value = Math.max(40, Math.min(220, tempo.value + delta));
  if (playing.value) {
    clearInterval(timer);
    timer = setInterval(beat, 30000 / tempo.value);
  }
}

function toggle() {
  if (playing.value) {
    clearInterval(timer);
    playing.value = false;
    position.value = -1;
  } else {
    if (!audio) audio = new AudioContext();
    playing.value = true;
    beat();
    timer = setInterval(beat, 30000 / tempo.value);
  }
}
</script>

<template>
  <main class="panel">
    <header>
      <span class="brand">PULSE</span>
      <span class="badge">4 / 4</span>
    </header>
    <section class="clock">
      <button class="speed" @click="adjust(-4)" :disabled="tempo <= 40">−4</button>
      <section class="value">
        <span class="bpm">{{ tempo }}</span>
        <span class="unit">BPM</span>
      </section>
      <button class="speed" @click="adjust(4)" :disabled="tempo >= 220">+4</button>
    </section>
    <div class="status">
      <span>{{ notes }} active · {{ strong }} accents</span>
      <span v-if="playing">Beat {{ position + 1 }} / 8</span>
      <span v-else>Stopped</span>
    </div>
    <section class="grid">
      <button
        v-for="(level, i) in pattern.levels"
        :key="i"
        :class="{ pad: true, active: level === 1, accent: level === 2, live: position === i }"
        @click="pattern.cycle(Number(i))"
      >
        {{ Number(i) + 1 }}
      </button>
    </section>
    <span class="hint">Click a step to cycle through silent, normal and accented.</span>
    <footer>
      <button :disabled="notes === 0" @click="pattern.clear()">Clear</button>
      <button @click="pattern.fill()">Restore</button>
      <button class="start" @click="toggle">{{ playing ? "Stop" : "Start" }}</button>
    </footer>
  </main>
</template>

<style>
.panel {
  display: flex;
  flex-direction: column;
  padding: 28px;
  background: linear-gradient(165deg, #242236, #171626);
  color: #f3edfe;
  font-family: "Segoe UI";
  font-size: 15px;
  width: 100%;
  height: 100%;
  gap: 16px;
}
header,
footer,
.grid,
.status,
.clock {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.brand {
  font-size: 16px;
  font-weight: 700;
  letter-spacing: 3px;
  color: #ecb5fe;
}
.badge {
  padding: 5px 14px;
  border-radius: 20px;
  font-weight: 600;
  background-color: #3a354d;
}
.clock {
  padding: 0 46px;
}
.value {
  display: flex;
  flex-direction: column;
  align-items: center;
}
.bpm {
  font-family: "Cascadia Mono", Consolas;
  font-weight: 600;
  font-size: 76px;
}
.unit {
  font-size: 13px;
  letter-spacing: 2px;
  color: #b7adcb;
  font-weight: 600;
}
button {
  display: flex;
  align-items: center;
  justify-content: center;
  font-family: "Segoe UI";
  border-radius: 12px;
  border: 1px solid #49445e;
  padding: 12px 19px;
  background-color: #353149;
  color: #f3edfe;
  font-size: 16px;
  font-weight: 600;
}
button:hover {
  background-color: #514966;
}
button:disabled {
  opacity: 0.4;
}
.speed {
  width: 60px;
  height: 60px;
  border-radius: 30px;
  padding: 0;
  font-size: 19px;
}
.status {
  margin-top: 12px;
  color: #d3cae5;
  font-size: 14px;
}
.pad {
  flex: 1;
  height: 72px;
  border-width: 3px;
  padding: 0;
  color: #a6a0bd;
}
.active {
  background-color: #a79aef;
  border-color: #a79aef;
  color: #28233a;
}
.accent {
  background-color: #f5b674;
  border-color: #f5b674;
  color: #4a2a12;
}
.pad:hover {
  background-color: #fbdbfa;
  color: #472e4e;
}
.live {
  border-color: #ffffff;
  box-shadow: 0 0 16px #f4d0ff66;
}
.hint {
  color: #aca1c2;
  font-size: 13px;
}
footer {
  margin-top: auto;
}
.start {
  flex: 1;
  background-color: #edbeff;
  color: #311d47;
}
.start:hover {
  background-color: #f4ddff;
}
</style>
