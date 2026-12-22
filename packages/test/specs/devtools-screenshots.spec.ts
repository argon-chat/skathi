import { test } from "bun:test";
import { join } from "node:path";
import { ARTIFACTS_DIR, launch, WINDOWS } from "../src/index";
import { controls, type InspectorState } from "./_native-inspector";

// A frame's worth of layout, style and script work, so the recording and the live charts have
// something to show. `globalThis.__busy = false` stops it.
const BUSY = `(() => {
  const host = document.createElement("div");
  host.id = "busy";
  host.style.cssText = "position:absolute;left:0;top:0;width:240px;height:120px;overflow:hidden;opacity:0.01";
  for (let i = 0; i < 160; i++) {
    const b = document.createElement("div");
    b.style.cssText = "display:inline-block;height:6px;background:#3b82f6;margin:1px";
    host.appendChild(b);
  }
  document.body.appendChild(host);
  globalThis.__busy = true;
  let n = 0;
  const step = () => {
    if (!globalThis.__busy) return host.remove();
    n++;
    const until = performance.now() + 3 + (n % 7);
    let x = 0;
    while (performance.now() < until) x += Math.sqrt(n + x);
    for (const b of host.children) b.style.width = ((n * 7 + x) % 40) + 4 + "px";
    requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
  return 0;
})()`;

test.skipIf(!WINDOWS || !process.env.CI)(
  "native inspector review images",
  async () => {
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(req) {
        return Response.json({ path: new URL(req.url).pathname, items: [1, 2, 3] });
      },
    });
    const app = await launch({ app: "hello", label: "dt-review", env: { SK_DIALOGS: "system" } });
    const shot = (name: string) => inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", `${name}.png`));
    const inspector = await launch({ app: "devtools", inspector: app });
    try {
      const ui = controls(inspector);
      const node = (await app.query(".mark")).nodes[0]!.id;
      await ui.wait((s) => s.timing.treePaint > 0);
      await ui.palette("Keep the app awake");
      await app.eval(
        'const p = document.createElement("p"); p.id = "text-probe"; const em = document.createElement("em"); ' +
          'em.textContent = "inline"; p.appendChild(document.createTextNode("Text nodes read as text, ")); ' +
          'p.appendChild(em); p.appendChild(document.createTextNode(" and short ones sit on their element.")); ' +
          "p.addEventListener('click', () => {}); p.addEventListener('pointerenter', () => {}); " +
          "document.body.appendChild(p); 0",
      );
      const probe = (await app.query("#text-probe")).nodes[0]!.id;
      await app.eval(
        'console.log("%cReady%c Hello","color:#ffffff;background:#14765d","",{mounted:true,items:[1,2,{active:true}]}); console.warn("Sample warning"); 0',
      );
      const log = await ui.wait((s) => s.lines.some((l) => l.text.includes("Ready Hello")));
      await ui.action("object", { path: "log/" + log.lines.find((l) => l.text.includes("Ready Hello"))!.seq + "/0" });
      await app.eval(
        'localStorage.setItem("theme","system");localStorage.setItem("locale","en-US");sessionStorage.setItem("active","yes");0',
      );
      await ui.action("panel", { panel: "Performance" });
      await ui.action("perf", { op: "timeline" });
      await ui.action("tool", { request: { cmd: "trace", op: "recording-start" } });
      await ui.wait((s) => s.tools.data.trace?.recording === true);
      await app.eval(BUSY);
      await app.eval(
        '["profile","preferences","recent","settings"].forEach(name=>fetch("http://127.0.0.1:' +
          server.port +
          '/api/"+name).catch(()=>{}));0',
      );
      await Bun.sleep(250);
      await ui.action("tool", { request: { cmd: "trace", op: "mark", label: "Data loaded" } });
      await Bun.sleep(550);
      await ui.action("tool", { request: { cmd: "trace", op: "recording-stop" } });
      await ui.wait((s) => s.tools.data.trace?.recording === false);
      await app.eval("globalThis.__busy = false; 0");
      const recorded = await ui.wait((s) => !!s.tools.data.frames?.frames.length && s.perf.view === null);
      const frame = recorded.tools.data.frames!.frames.reduce((a, b) => (a.spanCount > b.spanCount ? a : b));
      await ui.action("tool", { request: { cmd: "trace", op: "frame", frameId: frame.id } });
      await ui.wait((s) => !!s.tools.data.frame);
      const net = await ui.wait((s) => s.network.length >= 4);
      await ui.action("tool", { request: { cmd: "net_detail", seq: net.network[0] } });
      await ui.wait((s) => !!s.tools.data.net_detail);
      await ui.action("tool", { request: { cmd: "allocations", op: "start" } });
      await app.eval('console.log("Loaded", {count:4});0');
      await Bun.sleep(150);
      await ui.action("tool", { request: { cmd: "allocations", op: "stop" } });
      for (const theme of ["light", "dark"]) {
        await ui.palette(`${theme} theme`);
        for (const panel of ["Elements", "Console", "Network", "Performance", "Memory", "Application"]) {
          const before = await ui.action("panel", { panel });
          await ui.wait((s) => s.frame > before.frame && s.panel === panel && s.theme === theme);
          if (panel === "Elements") {
            await ui.action("select-node", { node });
            await ui.wait((s) => s.rules?.id === node);
          }
          if (panel === "Memory") await ui.wait((s) => !!s.tools.data.mem);
          if (panel === "Application") {
            await ui.action("section", { section: "Local storage" });
            await ui.wait((s) => !!s.tools.data.local);
          }
          await Bun.sleep(150);
          await shot(`${panel}-${theme}`);
          if (panel === "Elements") {
            await ui.action("select-node", { node: probe });
            await ui.key("right");
            const open = await ui.wait((s) => s.rows.some((r) => r.kind === "text" && r.text.startsWith("Text nodes")));
            const text = open.rows.find((r) => r.kind === "text" && r.text.startsWith("Text nodes"))!.id;
            await ui.action("select-node", { node: text });
            await ui.wait((s) => s.styles?.id === probe);
            await Bun.sleep(150);
            await shot(`Elements-text-${theme}`);
            await ui.action("side", { side: "Listeners" });
            await Bun.sleep(150);
            await shot(`Elements-listeners-${theme}`);
            await ui.action("side", { side: "Styles" });
          }
          if (panel === "Performance") {
            for (const tab of ["Bottom-up", "Call tree"]) {
              await ui.action("perf", { op: "tab", tab });
              await Bun.sleep(150);
              await shot(`${panel}-${tab}-${theme}`);
            }
            await ui.action("perf", { op: "tab", tab: "Summary" });
          }
          if (panel === "Application") {
            await ui.action("section", { section: "Dialogs" });
            await ui.wait((s) => !!s.tools.data.dialog);
            await Bun.sleep(150);
            await shot(`Application-dialogs-${theme}`);
          }
        }
        await ui.palette("Settings");
        await ui.wait((s) => s.settings.open && !!s.settings.awakeHolds);
        await Bun.sleep(150);
        await shot(`Settings-${theme}`);
        await ui.key("escape");
      }
      // The monitor scrolls in from the right: wait for a full window of samples.
      await app.eval(BUSY);
      await ui.action("panel", { panel: "Performance" });
      await ui.action("perf", { op: "monitor" });
      const full = Date.now() + 45000;
      while ((await ui.state()).samples < 120 && Date.now() < full) await Bun.sleep(500);
      for (const theme of ["light", "dark"]) {
        await ui.palette(`${theme} theme`);
        await Bun.sleep(300);
        await shot(`Performance-monitor-${theme}`);
      }
      await app.eval("globalThis.__busy = false; 0");
    } finally {
      await inspector.close();
      server.stop(true);
      await app.close();
    }
  },
  150000,
);

test.skipIf(!WINDOWS || !process.env.CI)(
  "native inspector saved recording images",
  async () => {
    const app = await launch({ app: "hello", label: "dt-review-recording" });
    const inspector = await launch({ app: "devtools", inspector: app });
    const path = join(inspector.slotDir, "hello-performance.json.gz");
    try {
      const ui = controls(inspector);
      await ui.action("panel", { panel: "Performance" });
      await ui.action("tool", { request: { cmd: "trace", op: "recording-start" } });
      await ui.wait((s) => s.tools.data.trace?.recording === true);
      await app.eval(BUSY);
      await ui.wait((s) => s.recording.samples > 3);
      await ui.action("tool", { request: { cmd: "trace", op: "mark", label: "Menu opened" } });
      await Bun.sleep(400);
      await ui.action("tool", { request: { cmd: "trace", op: "recording-stop" } });
      await ui.wait((s) => s.tools.data.trace?.recording === false && s.perf.spans > 0);
      await ui.action("perf", { op: "timeline" });
      await ui.action("recording", { op: "save", path });
      await ui.wait((s) => s.recording.failed === false);
      await Bun.sleep(150);
      await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", "Performance-saved.png"));
    } finally {
      await app.close();
    }
    const viewer = await launch({ app: "devtools", inspector: "standalone", args: ["--recording", path] });
    try {
      const ui = controls(viewer);
      await ui.wait((s) => s.recording.file !== null);
      for (const theme of ["light", "dark"]) {
        await ui.palette(`${theme} theme`);
        for (const op of ["timeline", "monitor"]) {
          await ui.action("perf", { op });
          await Bun.sleep(300);
          await viewer.screenshot(join(ARTIFACTS_DIR, "native-inspector", `Recording-${op}-${theme}.png`));
        }
      }
    } finally {
      await viewer.close();
      await inspector.close();
    }
  },
  60000,
);

test.skipIf(!WINDOWS || !process.env.CI)(
  "native inspector heap snapshot images",
  async () => {
    const app = await launch({ app: "hello", label: "dt-review-heap" });
    const inspector = await launch({ app: "devtools", inspector: app });
    try {
      const ui = controls(inspector);
      const heap = (op: string, args: Record<string, unknown> = {}) => ui.action("heap", { op, ...args });
      const shot = async (name: string) => {
        await Bun.sleep(300);
        await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", `Heap-${name}.png`));
      };
      const take = async (count: number) => {
        await heap("take");
        await ui.wait((s) => s.heap.shots.length === count && !s.heap.busy);
      };
      await ui.action("panel", { panel: "Memory" });
      await heap("open");
      await shot("empty");
      await app.eval(
        `class ChatMessage { constructor(i) { this.id = i; this.text = "Message number " + i; this.tags = ["unread", i]; } }
         globalThis.store = { messages: new Map(), panels: [] };
         globalThis.receive = (from, n) => { for (let i = from; i < from + n; i++) store.messages.set(i, new ChatMessage(i)); };
         receive(0, 400); 0`,
      );
      await take(1);
      await app.eval(
        `receive(400, 250); for (let i = 0; i < 40; i++) store.messages.delete(i);
         for (let i = 0; i < 6; i++) {
           const panel = document.createElement("section");
           for (let k = 0; k < 4; k++) panel.appendChild(document.createElement("button"));
           document.body.appendChild(panel); panel.remove(); store.panels.push(panel);
         } 0`,
      );
      await take(2);
      for (const theme of ["light", "dark"]) {
        await ui.palette(`${theme} theme`);
        await heap("base");
        await ui.wait((s) => !s.heap.busy);
        await shot(`summary-${theme}`);
        await heap("base", { snapshot: 0 });
        await ui.wait((s) => !s.heap.busy);
        await heap("expand", { name: "ChatMessage" });
        const open = await ui.wait((s) => s.heap.objects.length > 0);
        await shot(`comparison-${theme}`);
        await heap("object", { node: open.heap.objects[0]!.node });
        await ui.wait((s) => s.heap.selected !== null);
        await shot(`retainers-${theme}`);
        await heap("detached");
        await ui.wait((s) => !s.heap.busy);
        await heap("expand", { name: "section" });
        const elements = await ui.wait((s) => s.heap.objects.length > 0);
        await heap("object", { node: elements.heap.objects[0]!.node });
        await ui.wait((s) => s.heap.selected !== null);
        await shot(`detached-${theme}`);
      }
    } finally {
      await inspector.close();
      await app.close();
    }
  },
  60000,
);

test.skipIf(!WINDOWS || !process.env.CI)(
  "native inspector components, issues, editing and emulation images",
  async () => {
    const app = await launch({
      app: "packages/test/fixtures/devtools-components/src/main.ts",
      label: "dt-review-features",
    });
    const inspector = await launch({ app: "devtools", inspector: app });
    const shot = (name: string) => inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", `${name}.png`));
    try {
      const ui = controls(inspector);
      const named = (s: InspectorState, name: string) => s.components.names.find(([, n]) => n === name)?.[0];
      const probe = (await app.query(".probe")).nodes[0]!.id;
      await ui.wait((s) => s.rows.length > 0);
      await ui.action("panel", { panel: "Components" });
      await ui.wait((s) => named(s, "Counter") !== undefined);
      await app.send("click", { selector: ".counter" });
      await app.send("click", { selector: ".counter" });
      for (const theme of ["light", "dark"]) {
        await ui.palette(`${theme} theme`);
        const tree = await ui.action("panel", { panel: "Components" });
        await ui.action("component", { id: named(tree, "Counter") });
        await ui.wait((s) => s.theme === theme && (s.components.detail?.events.length ?? 0) > 0);
        await Bun.sleep(150);
        await shot(`Components-${theme}`);
        await ui.action("component-view", { store: "cart" });
        await ui.wait((s) => s.components.stores?.cart !== undefined);
        await Bun.sleep(150);
        await shot(`Components-pinia-${theme}`);

        await ui.action("panel", { panel: "Issues" });
        await ui.wait((s) => (s.issues?.length ?? 0) > 0);
        await Bun.sleep(150);
        await shot(`Issues-${theme}`);

        await ui.action("panel", { panel: "Elements" });
        await ui.action("select-node", { node: probe });
        await ui.wait((s) => s.rules?.id === probe);
        await ui.action("bar", { cls: false });
        await ui.action("force", { state: "hover" });
        await ui.wait((s) => s.edit.forced[probe]?.includes("hover") === true && s.styles?.id === probe);
        await Bun.sleep(200);
        await shot(`Elements-hov-${theme}`);
        await ui.action("force", { state: "hover" });
        await ui.action("bar", { cls: true });
        await ui.wait((s) => s.edit.cls && s.edit.forced[probe] === undefined);
        await Bun.sleep(150);
        await shot(`Elements-cls-${theme}`);
        await ui.action("bar", { cls: true });

        await ui.action("tool", { request: { cmd: "emulate", feature: "prefers-color-scheme", value: "dark" } });
        await ui.action("tool", { request: { cmd: "emulate", cpu: 4 } });
        await ui.palette("Settings");
        await ui.wait((s) => s.settings.open && s.emulation?.cpu === 4);
        await ui.action("settings-end", {});
        await Bun.sleep(150);
        await shot(`Settings-emulation-${theme}`);
        await ui.key("escape");
        await ui.action("tool", { request: { cmd: "emulate", reset: true } });
      }
    } finally {
      await inspector.close();
      await app.close();
    }
  },
  120000,
);
