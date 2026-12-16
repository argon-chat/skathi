// What an app sees of the edition it runs on. SK_TEST_EDITION picks the host; SK_TEST_GPU_BELOW_CORE=1 says
// the GPU the run has is below WebGPU's core limits (CI's emulated Vulkan 1.1 device).

import { afterAll, expect, test } from "bun:test";
import { EDITION, launch, testHost } from "../src/index";

const T = 60_000;
const host = await testHost();
const app = await launch({ app: "packages/test/fixtures/editions/src/main.ts", window: [320, 200], label: "editions" });
afterAll(async () => {
  await app.close();
});
await app.locator("#ready").waitFor();

async function result(which: "probe" | "adapter"): Promise<unknown> {
  await app.eval(`__SK_TEST_EDITIONS__.result = null; __SK_TEST_EDITIONS__.start(${JSON.stringify(which)}); 1`);
  let raw = "null";
  for (const end = Date.now() + 20_000; raw === "null" && Date.now() < end; await Bun.sleep(50)) {
    raw = String(await app.eval("String(__SK_TEST_EDITIONS__.result)"));
  }
  if (raw === "null") throw new Error(`the ${which} did not settle in 20 s`);
  const got = JSON.parse(raw) as { value?: unknown; failed?: string };
  expect(got.failed).toBeUndefined();
  return got.value;
}

test("the app runs on the edition its host reports", async () => {
  expect(host.edition).toBe(EDITION);
  expect(await app.eval("__SK_TEST_EDITIONS__.edition")).toBe(EDITION);
});

test.if(EDITION === "iot")(
  "the iot host leaves the desktop APIs out the way the web does, and stands in for its own",
  async () => {
    for (const module of ["gpu", "gamepad"]) expect(host.stdModules.has(module)).toBe(false);
    for (const module of ["fs", "serial", "hid", "usb", "process", "ffi", "network"])
      expect(host.stdModules.has(module)).toBe(true);
    for (const feature of ["webgpu", "tray", "notifications", "dialogs", "gamepad", "hotkeys", "webview"]) {
      expect(host.features.has(feature)).toBe(false);
    }

    const p = (await result("probe")) as Record<string, unknown>;
    expect(p.edition).toBe("iot");
    expect(p.features).not.toContain("webgpu");
    expect(p.web).toEqual({ gpu: false, webgpuContext: null, getGamepads: false });
    expect(p.tray).toEqual({ available: false, set: "NotSupportedError" });
    expect(p.hotkeys).toEqual({ available: false, setBindings: "NotSupportedError", captureOnce: "NotSupportedError" });
    expect(p.notifications).toEqual({ available: false, show: "NotSupportedError" });
    expect(p.pickers).toEqual([]);
    expect(p.gpuModule).toEqual({
      layout: 16,
      timer: "NotSupportedError",
      readBuffer: "NotSupportedError",
      readTexture: "NotSupportedError",
    });
    expect(p.gamepads).toBe(false);
    expect(p.network).toBe("none");
    expect(p.keyPairs).toEqual(["none", "none", "none", "none", "none", "none"]);
  },
  T,
);

test.if(EDITION === "iot")(
  "a click on <input type=file> opens no dialog, scripted or not",
  async () => {
    const clicks = (await app.eval("__SK_TEST_EDITIONS__.fileClicks")) as number;
    await app.locator("#file").click({ real: true });
    await Bun.sleep(500);
    expect(await app.eval("__SK_TEST_EDITIONS__.fileClicks")).toBe(clicks + 1);
    expect(await app.dialogs()).toEqual([]);
  },
  T,
);

test.if(EDITION === "desktop" && process.env.SK_TEST_GPU_BELOW_CORE === "1")(
  "on a GPU below WebGPU's core limits the desktop host has navigator.gpu and no adapter",
  async () => {
    expect(host.features.has("webgpu")).toBe(true);
    expect(await result("adapter")).toBeNull();
  },
  T,
);
