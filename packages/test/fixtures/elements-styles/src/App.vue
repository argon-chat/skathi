<script setup lang="ts">
import { ref } from "vue";

// One node of crates/sk-app/examples/node_graph.rs beside the same boxes made of page elements,
// while the page around both changes: a query container, the faces of a font, the element itself.
const wide = ref(true);
const shown = ref(true);
const count = ref(0);
Object.assign(globalThis, {
  widen: (on: boolean) => (wide.value = on),
  grow: (nodes: number) => (count.value = nodes),
  removeLater: async () => {
    await new Promise<void>((done) => setTimeout(() => done(), 20));
    shown.value = false;
  },
});
const rows = ["Roughness 4.80", "UV offset 1.75", "Metallic 6.04", "Threshold 8.65"];
</script>

<template>
  <main class="app">
    <section v-for="side in ['program', 'page']" :key="side" class="pane" :class="[side, { wide }]">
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
        </div>
      </div>
    </section>
    <node-graph v-if="shown" class="graph focusable" tabindex="0" />
    <frame-probe class="probe" face="Solo" />
    <template v-if="count">
      <section class="pane tall program"><node-graph class="graph" :count="count" /></section>
      <section class="pane tall page"><node-graph :key="count" class="graph" :count="count" /></section>
    </template>
  </main>
</template>

<style scoped>
@font-face {
  font-family: "Twin";
  font-weight: 400;
  src: url("../../fonts/src/fonts/PressStart2P-Regular.ttf");
}
@font-face {
  font-family: "Solo";
  src: url("../../fonts/src/fonts/PressStart2P-Regular.ttf");
}
.app {
  --grid: transparent;
  --wire: transparent;
  --accent: transparent;
  height: 100%;
  background: #101216;
  color: #e6e8ec;
  font:
    13px/18px "Twin",
    sans-serif;
}
.pane {
  container-type: inline-size;
  position: absolute;
  top: 10px;
  left: 10px;
  width: 240px;
  height: 160px;
  overflow: hidden;
  background: #17191d;
}
.pane.wide {
  width: 320px;
}
.page {
  left: 350px;
}
.pane.tall {
  --wire: #5f6b80;
  z-index: 1;
  width: 330px;
  height: 380px;
}
.graph {
  position: absolute;
  inset: 0;
}
.node,
.head,
.row {
  position: absolute;
  box-sizing: border-box;
}
.node {
  border: 1px solid #6a7180;
  background: #22252b;
}
.head {
  line-height: 28px;
  font-weight: 700;
  text-align: center;
  background: #3a3f48;
}
.row {
  line-height: 20px;
  font-size: 4cqw;
  text-align: center;
}
@container (min-width: 300px) {
  .head {
    background: #803040;
  }
  .row {
    color: #ffb454;
  }
}
.badge {
  display: none;
}
.focusable {
  inset: auto auto 10px 10px;
  width: 300px;
  height: 160px;
}
.focusable:focus .node .head {
  background: #2f62d9;
}
.probe {
  position: absolute;
  left: 350px;
  bottom: 10px;
  width: 120px;
  height: 30px;
}
</style>
