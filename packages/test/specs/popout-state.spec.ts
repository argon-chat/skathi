import { expect, test } from "bun:test";
import { launch, MACOS, WINDOWS } from "../src/index";

test.if(WINDOWS || MACOS)(
  "SkWindow reports native state transitions without activation",
  async () => {
    const app = await launch({
      app: "packages/test/fixtures/popout-menu/src/main.ts",
      window: [480, 320],
      label: "popout-state",
    });
    try {
      await app.locator("#anchor").waitFor();
      const run = (expr: string) => app.eval("(m=>{" + expr + "})(__SK_TEST_MENU__)");
      const until = async (expr: string) => {
        for (let end = Date.now() + 8000; Date.now() < end;) {
          if (await run("return " + expr)) return;
          await Bun.sleep(40);
        }
        throw new Error("Timed out waiting for " + expr);
      };
      if (MACOS) {
        await run("m.S.maximized=true;m.S.control=true;return true");
        await until("m.control?.maximized && m.events.length === 1");
        await run("m.control.toggleMaximize();return true");
        await until("!m.control.maximized");
        await run("m.control.maximize();return true");
        await until("m.control.maximized");
        await run("m.control.unmaximize();return true");
        await until("!m.control.maximized");
        expect(await run("return m.events")).toEqual([
          "maximize,false,true",
          "unmaximize,false,false",
          "maximize,false,true",
          "unmaximize,false,false",
        ]);
        return;
      }
      await run("m.S.resizable=false;m.S.maximized=true;m.S.control=true;return true");
      await until("m.control?.getBounds() && JSON.parse(__sk_window_popouts()).some(w=>w.title==='Control'&&w.shown)");
      expect(
        await run(
          "m.control.maximize();m.control.toggleMaximize();m.control.unmaximize();return [m.control.maximized,m.control.minimized]",
        ),
      ).toEqual([false, false]);
      await run("m.control.minimize();return true");
      await until("m.control.minimized");
      await run("m.control.restore();return true");
      await until("!m.control.minimized");
      expect(await run("return m.events")).toEqual(["minimize,true,false", "restore,false,false"]);
      expect(await run("return JSON.parse(__sk_window_popouts()).some(w=>w.foreground)")).toBe(false);
    } finally {
      await app.close();
    }
  },
  30000,
);
