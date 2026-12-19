import { expect } from "bun:test";
import { launch } from "../src/index";
import { controls } from "./_native-inspector";
import { requires, webgpu } from "./_capabilities";

requires(await webgpu())(
  "GPU shaders write through to the bound writer and reset its default",
  async () => {
    const app = await launch({ app: "packages/test/fixtures/gpu-shader/src/main.ts", label: "native-shaders" });
    try {
      const inspector = await launch({ app: "devtools", inspector: app });
      try {
        const ui = controls(inspector);
        await app.eval("__SK_TEST_GPU_SHADER__.start();0");
        const deadline = Date.now() + 30000;
        while (!(await app.eval("!!__SK_TEST_GPU_SHADER__.state.result"))) {
          if (Date.now() > deadline) throw Error("Shader pass did not finish");
          await Bun.sleep(50);
        }
        expect(String(await app.eval("__SK_TEST_GPU_SHADER__.state.result"))).not.toContain("failed");
        await ui.action("panel", { panel: "Application" });
        await ui.action("section", { section: "GPU shaders" });
        const initial = await ui.wait((s) => !!s.tools.data.shaders);
        const bindings = initial.tools.data.shaders!.flatMap((s) => s.bindings);
        const grade = bindings.find((b) => b.fields.some((f) => f.name === "gain"));
        expect(grade).toBeDefined();
        const draw = async () => {
          await app.eval("globalThis.__pixel=null;__SK_GRADE__.draw().then(p=>__pixel=p.join(','));0");
          while (!(await app.eval("!!__pixel"))) {
            if (Date.now() > deadline) throw Error("GPU readback did not finish");
            await Bun.sleep(30);
          }
          return app.eval("__pixel");
        };
        const initialPixels = await draw();
        const update = async (op: string, value: string, expected: number) => {
          await ui.action("tool", { request: { cmd: "shaders", binding: grade!.binding, op, field: "gain", value } });
          await ui.wait(
            (s) =>
              !!s.tools.data.shaders?.some((g) =>
                g.bindings.some(
                  (b) =>
                    b.binding === grade!.binding && b.fields.some((f) => f.name === "gain" && f.value[0] === expected),
                ),
              ),
          );
        };
        await update("set", "0", 0);
        const changed = await draw();
        expect(changed).not.toEqual(initialPixels);
        await update("reset", "", 1);
        expect(await draw()).not.toEqual(changed);
      } finally {
        await inspector.close();
      }
    } finally {
      await app.close();
    }
  },
  120000,
);
