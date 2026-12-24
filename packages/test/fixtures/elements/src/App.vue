<script setup lang="ts">
import { ref } from "vue";

// What crates/sk-app/examples/node_graph.rs paints for one node, beside elements of the page that
// have the same classes and places.
const shown = ref(true);
Object.assign(globalThis, { showProbe: (on: boolean) => (shown.value = on) });
const rows = ["Roughness 4.80", "UV offset 1.75", "Metallic 6.04", "Threshold 8.65"];
</script>

<template>
  <main class="app">
    <div v-for="look in ['plain', 'inside', 'scaled']" :key="look" class="pair">
      <section v-for="side in ['program', 'page']" :key="side" class="pane" :class="[look, side]">
        <div class="under" />
        <node-graph v-if="side === 'program'" class="graph" count="1" />
        <div v-else class="graph">
          <div class="node" style="left: 24px; top: 24px; width: 200px; height: 116px">
            <div class="head" style="left: 0; top: 0; width: 198px; height: 28px">Texture 0</div>
            <div
              v-for="(row, at) in rows"
              :key="row"
              class="row"
              :style="{ left: 0, top: `${31 + at * 20}px`, width: '198px', height: '20px' }"
            >
              {{ row }}
            </div>
            <div class="port" style="left: 195px; top: 37px" />
            <div class="port" style="left: -5px; top: 57px" />
          </div>
          <div class="badge" style="right: 12px; bottom: 12px; width: 100px; height: 24px">1 nodes</div>
        </div>
        <div class="over" />
      </section>
    </div>
    <ghost-box class="ghost">nobody paints this</ghost-box>
    <frame-probe v-show="shown" class="probe" />
  </main>
</template>

<style scoped>
.app {
  --grid: transparent;
  --wire: transparent;
  --accent: #6f9bff;
  display: flex;
  height: 100%;
  background: #101216;
  color: #e6e8ec;
  font:
    13px/18px "Segoe UI",
    "SF Pro Text",
    sans-serif;
}
.pair {
  display: flex;
  flex-direction: column;
}
.pane {
  position: relative;
  width: 260px;
  height: 200px;
  margin: 10px;
  overflow: hidden;
  background: #17191d;
}
.inside {
  width: 200px;
  border-radius: 40px;
  opacity: 0.6;
}
.scaled {
  transform: scale(0.75);
}
.graph {
  position: absolute;
  inset: 0;
}
.under {
  position: absolute;
  inset: 60px 0 100px 0;
  background: #7a2f5b;
}
.over {
  position: absolute;
  inset: 90px 40px 40px 90px;
  background: rgb(40 160 90 / 0.5);
}
.node,
.head,
.row,
.port,
.badge {
  position: absolute;
  box-sizing: border-box;
}
.node {
  border: 1px solid #6a7180;
  border-radius: 8px;
  background: #22252be0;
  box-shadow: 0 4px 12px rgb(0 0 0 / 0.5);
}
.head {
  line-height: 28px;
  font-weight: 600;
  text-align: center;
  text-decoration: underline wavy var(--accent);
  border-radius: 7px 7px 0 0;
  background: linear-gradient(90deg, var(--accent), #22252b);
}
.row {
  padding: 0;
  line-height: 20px;
  font-size: 12px;
  text-align: center;
  color: #9aa1ad;
}
.row + .row {
  border-top: 1px dashed #6a7180;
}
.port {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--accent);
}
.badge {
  line-height: 24px;
  text-align: center;
  font-size: 12px;
  border-radius: 12px;
  background: #22252b;
}
.probe {
  position: absolute;
  left: 560px;
  bottom: 0;
  width: 120px;
  height: 30px;
}
.ghost {
  position: absolute;
  left: 700px;
  bottom: 0;
  width: 120px;
  height: 30px;
  background: #334455;
}
</style>
