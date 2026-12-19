import { test } from "bun:test";
import { join } from "node:path";
import { ARTIFACTS_DIR, launch, WINDOWS } from "../src/index";
import { controls } from "./_native-inspector";

test.skipIf(!WINDOWS || !process.env.CI)(
  "native inspector review images",
  async () => {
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
          'console.log("%cReady%c Hello","color:#ffffff;background:#14765d","",{mounted:true}); console.warn("Sample warning"); 0',
        );
        await ui.wait((s) => s.lines.some((l) => l.text.includes("Ready Hello")));
        for (const theme of ["light", "dark"]) {
          await ui.palette(`${theme} theme`);
          for (const panel of ["Elements", "Console"]) {
            const before = await ui.action("panel", { panel });
            await ui.wait((s) => s.frame > before.frame && s.panel === panel && s.theme === theme);
            await inspector.screenshot(join(ARTIFACTS_DIR, "native-inspector", `${panel}-${theme}.png`));
          }
        }
      } finally {
        await inspector.close();
      }
    } finally {
      await app.close();
    }
  },
  90000,
);
