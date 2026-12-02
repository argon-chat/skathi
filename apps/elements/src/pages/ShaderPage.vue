<script setup lang="ts">
import { reactive } from "vue";
import { nav } from "../demo";

// The recorder crops to the scene. Every animation here has a period that divides 6 s, the clips' loop window.

type Ripple = { at: number; x: number; y: number };
const tiles = ["Photos", "Music", "Files"];
const ripples = reactive<Ripple[]>(tiles.map(() => ({ at: -100, x: 0.5, y: 0.5 })));

function ripple(i: number, e: MouseEvent) {
  const el = e.currentTarget as HTMLElement;
  const r = el.getBoundingClientRect();
  ripples[i] = { at: performance.now() / 1000, x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height };
}
const rippleShading = (r: Ripple) => `click-ripple(#ffffff60, ${r.at}, ${r.x}, ${r.y})`;
</script>

<template>
  <div class="page shader-page">
    <div class="scene" :class="nav.id" data-demo-crop>
      <template v-if="nav.id === 'tinted-glass'">
        <div class="bars">
          <span style="background: #fbf7ee" />
          <span style="background: #ffd65c" />
          <span style="background: #ff8fc2" />
          <span style="background: #7fd3ff" />
          <span style="background: #1e2a5c" />
        </div>
        <div class="toolbar">
          <span>Inbox</span>
          <span>Drafts</span>
          <span>Sent</span>
          <span>Archive</span>
        </div>
      </template>

      <template v-else-if="nav.id === 'aurora'">
        <div class="aurora-band" />
        <div class="word">aurora</div>
      </template>

      <template v-else-if="nav.id === 'contrast-check'">
        <div class="ramp" />
        <div class="check">
          <strong>Release notes</strong>
          <span>White text, checked against everything behind it.</span>
        </div>
      </template>

      <template v-else-if="nav.id === 'overlay-tint'">
        <div class="shapes">
          <i class="disc d1" />
          <i class="disc d2" />
          <i class="disc d3" />
          <div class="word dim">overlay</div>
        </div>
        <div class="overlay" />
      </template>

      <template v-else-if="nav.id === 'sdf-badge'">
        <div class="badges">
          <div class="badge b1">3 new</div>
          <div class="badge b2">Mentions</div>
          <div class="badge b3">12</div>
        </div>
      </template>

      <template v-else-if="nav.id === 'click-ripple'">
        <div class="tiles">
          <div
            v-for="(name, i) in tiles"
            :key="name"
            class="tile"
            :data-demo="`tile-${i}`"
            :style="{ '--shading': rippleShading(ripples[i]!) }"
            @mousedown="ripple(i, $event)"
          >
            {{ name }}
          </div>
        </div>
      </template>

      <template v-else-if="nav.id === 'film-grain'">
        <div class="sunset" />
        <div class="grain" />
        <span class="label left">plain</span>
        <span class="label right">film-grain</span>
      </template>

      <template v-else-if="nav.id === 'frosted-panel'">
        <div class="shapes">
          <i class="disc m1" />
          <i class="disc m2" />
          <i class="disc m3" />
        </div>
        <div class="frosted">
          <strong>Now playing</strong>
          <span>Track 4 · 3:12</span>
        </div>
      </template>

      <template v-else-if="nav.id === 'glass-button'">
        <div class="shapes">
          <i class="disc g1" />
          <i class="disc g2" />
          <div class="word">refraction</div>
        </div>
        <div class="glass">Continue</div>
      </template>
    </div>
  </div>
</template>

<style>
.shader-page {
  align-items: center;
  justify-content: center;
}
.scene {
  position: relative;
  width: 960px;
  height: 240px;
  overflow: hidden;
  background: #0d0c12;
  color: #fff;
  font-family: var(--font-display);
}
.scene .word {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 96px;
  font-weight: 700;
  letter-spacing: -2px;
  color: #f4f1fa;
}
.scene .word.dim {
  color: #c9c3d6;
}
.scene .shapes {
  position: absolute;
  inset: 0;
}
.scene .disc {
  position: absolute;
  border-radius: 50%;
}

/* tinted-glass */
.bars {
  position: absolute;
  inset: 0;
  display: flex;
}
.bars span {
  flex: 1;
}
.toolbar {
  position: absolute;
  left: 24px;
  top: 88px;
  width: 420px;
  height: 64px;
  display: flex;
  align-items: center;
  justify-content: space-around;
  border-radius: 16px;
  font-size: 18px;
  font-weight: 600;
  color: #fff;
  --shading: tinted-glass(#3d7fff, 0.35, 14px);
  animation: slide-492 3s ease-in-out infinite alternate;
}
@keyframes slide-492 {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(492px);
  }
}

/* aurora: 20° a second at speed 1, so speed 3 turns the hue once in 6 s */
.aurora-band {
  position: absolute;
  inset: 0;
  --shading: aurora(#ff5f6d, #3fd2c7, 3);
}

/* contrast-check */
.ramp {
  position: absolute;
  inset: 0;
  background: linear-gradient(90deg, #120f1f 0%, #3a2a7a 30%, #9a7cf0 55%, #ffd88a 78%, #fff6df 100%);
}
.check {
  position: absolute;
  left: 24px;
  top: 60px;
  width: 440px;
  height: 120px;
  padding: 22px 26px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  border-radius: 14px;
  color: #fff;
  font-size: 15px;
  --shading: contrast-check(#ffffff, 4.5);
  animation: slide-472 3s ease-in-out infinite alternate;
}
.check strong {
  font-size: 24px;
}
@keyframes slide-472 {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(472px);
  }
}

/* overlay-tint */
.scene.overlay-tint {
  background: linear-gradient(180deg, #a9bfe0 0%, #d9d2e6 55%, #efe3cf 100%);
}
.overlay-tint .word.dim {
  color: #3b3354;
}
.d1 {
  left: 90px;
  top: 40px;
  width: 150px;
  height: 150px;
  background: #3fd2c7;
}
.d2 {
  left: 430px;
  top: 70px;
  width: 110px;
  height: 110px;
  background: #f472b6;
}
.d3 {
  left: 720px;
  top: 30px;
  width: 170px;
  height: 170px;
  background: #7f8bff;
}
.overlay {
  position: absolute;
  left: 24px;
  top: 30px;
  width: 360px;
  height: 180px;
  border-radius: 18px;
  --shading: overlay-tint(#ff7a1a, 0.8);
  animation: slide-552 3s ease-in-out infinite alternate;
}
@keyframes slide-552 {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(552px);
  }
}

/* sdf-badge */
.scene.sdf-badge {
  background: #ece8f3;
}
.badges {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 56px;
}
.badge {
  height: 72px;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 20px;
  font-weight: 600;
  color: #fff;
}
.b1 {
  --shading: sdf-badge(#2b6cff, 12px);
  animation: grow-a 3s ease-in-out infinite alternate;
}
.b2 {
  --shading: sdf-badge(#e2459a, 12px);
  animation: grow-b 3s ease-in-out infinite alternate;
}
.b3 {
  --shading: sdf-badge(#16a37a, 12px);
  animation: grow-c 3s ease-in-out infinite alternate;
}
@keyframes grow-a {
  from {
    width: 130px;
  }
  to {
    width: 200px;
  }
}
@keyframes grow-b {
  from {
    width: 230px;
  }
  to {
    width: 170px;
  }
}
@keyframes grow-c {
  from {
    width: 72px;
  }
  to {
    width: 120px;
  }
}

/* click-ripple */
.tiles {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 24px;
}
.tile {
  width: 280px;
  height: 168px;
  display: flex;
  align-items: flex-end;
  padding: 18px 22px;
  border-radius: 16px;
  background: linear-gradient(135deg, #3a2f63, #1d1a2e);
  border: 1px solid #ffffff1f;
  font-size: 20px;
  font-weight: 600;
}

/* film-grain */
.sunset {
  position: absolute;
  inset: 0;
  background:
    radial-gradient(ellipse 60% 120% at 50% 110%, #ff9b5a 0%, #b3416a 35%, transparent 70%),
    linear-gradient(180deg, #0b0a1a 0%, #24163d 60%, #3d1d3f 100%);
}
.grain {
  position: absolute;
  left: 480px;
  top: 0;
  right: 0;
  bottom: 0;
  --shading: film-grain(0.06, 24);
}
.scene .label {
  position: absolute;
  bottom: 14px;
  font-family: var(--mono);
  font-size: 13px;
  color: #ffffffb0;
}
.label.left {
  left: 18px;
}
.label.right {
  right: 18px;
}

/* frosted-panel */
.m1 {
  left: 160px;
  top: 30px;
  width: 170px;
  height: 170px;
  background: #ff6fa8;
  animation: drift-a 6s ease-in-out infinite;
}
.m2 {
  left: 470px;
  top: 90px;
  width: 130px;
  height: 130px;
  background: #3fd2c7;
  animation: drift-b 6s ease-in-out infinite;
}
.m3 {
  left: 640px;
  top: 10px;
  width: 150px;
  height: 150px;
  background: #ffc94d;
  animation: drift-c 6s ease-in-out infinite;
}
@keyframes drift-a {
  50% {
    transform: translate(150px, 20px);
  }
}
@keyframes drift-b {
  50% {
    transform: translate(-120px, -60px);
  }
}
@keyframes drift-c {
  50% {
    transform: translate(-90px, 70px);
  }
}
.frosted {
  position: absolute;
  left: 270px;
  top: 40px;
  width: 420px;
  height: 160px;
  padding: 30px 34px;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 6px;
  border-radius: 24px;
  font-size: 15px;
  color: #ffffffd0;
  --shading: frosted-panel(18px, 13px, 14px, #ffffff26);
}
.frosted strong {
  font-size: 24px;
  color: #fff;
}

/* glass-button */
.g1 {
  left: 120px;
  top: 40px;
  width: 120px;
  height: 120px;
  background: #f472b6;
}
.g2 {
  left: 700px;
  top: 110px;
  width: 110px;
  height: 110px;
  background: #34d399;
}
.glass {
  position: absolute;
  left: 60px;
  top: 70px;
  width: 240px;
  height: 100px;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 50px;
  font-size: 20px;
  font-weight: 600;
  color: #fff;
  --shading: glass-button(16px, 30px, #ffffff20);
  animation: slide-600 3s ease-in-out infinite alternate;
}
@keyframes slide-600 {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(600px);
  }
}
</style>
