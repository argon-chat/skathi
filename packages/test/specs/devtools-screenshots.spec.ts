import { test } from "bun:test";
import { join } from "node:path";
import { ARTIFACTS_DIR, launch, WINDOWS } from "../src/index";
import { controls } from "./_native-inspector";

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
    const app = await launch({ app: "hello", label: "dt-review" });
    try {
      const inspector = await launch({ app: "devtools", inspector: app });
      try {
        const ui = controls(inspector);
        const node = (await app.query(".mark")).nodes[0]!.id;
        await ui.wait((s) => s.timing.treePaint > 0);
        await ui.action("select-node", { node });
        await ui.wait((s) => s.rules?.id === node);
        await app.eval(
          'console.log("%cReady%c Hello","color:#ffffff;background:#14765d","",{mounted:true,items:[1,2,{active:true}]}); console.warn("Sample warning"); 0',
        );
        const log = await ui.wait((s) => s.lines.some((l) => l.text.includes("Ready Hello")));
        await ui.action("object", { path: "log/" + log.lines.find((l) => l.text.includes("Ready Hello"))!.seq + "/0" });
        await app.eval(
          'localStorage.setItem("theme","system");localStorage.setItem("locale","en-US");sessionStorage.setItem("active","yes");0',
        );
        await ui.action("tool", { request: { cmd: "trace", op: "recording-start" } });
        await ui.wait((s) => s.tools.data.trace?.recording === true);
        await app.eval(
          '["profile","preferences","recent","settings"].forEach(name=>fetch("http://127.0.0.1:' +
            server.port +
            '/api/"+name).catch(()=>{}));0',
        );
        await ui.action("tool", { request: { cmd: "trace", op: "mark", label: "Data loaded" } });
        await Bun.sleep(450);
        await ui.action("tool", { request: { cmd: "trace", op: "recording-stop" } });
        await ui.wait((s) => s.tools.data.trace?.recording === false);
        await Bun.sleep(100);
        const recorded = await ui.wait((s) => !!s.tools.data.frames?.frames.length);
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
            if (panel === "Memory") await ui.wait((s) => !!s.tools.data.mem);
            if (panel === "Application") await ui.wait((s) => !!s.tools.data.local);
            await Bun.sleep(150);
            await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", `${panel}-${theme}.png`));
          }
        }
      } finally {
        await inspector.close();
      }
    } finally {
      server.stop(true);
      await app.close();
    }
  },
  90000,
);
