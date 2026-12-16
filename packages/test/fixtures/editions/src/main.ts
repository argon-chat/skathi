import { createApp, h } from "@skathi-native/runtime";
import { appHotkeys, appNotifications, appTray } from "skathi:app";
import { gamepads } from "skathi:gamepad";
import { GpuTimer, readBuffer, readTexture, struct, wgsl } from "skathi:gpu";
import { network } from "skathi:network";
import { runtime } from "skathi:runtime";

const errorName = (run: () => unknown): string => {
  try {
    run();
    return "none";
  } catch (e) {
    return (e as Error).name;
  }
};

const rejectionName = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "none";
  } catch (e) {
    return (e as Error).name;
  }
};

const noDevice = {} as GPUDevice;

const { subtle } = (
  globalThis as unknown as {
    crypto: { subtle: { generateKey(algorithm: object, extractable: boolean, usages: string[]): Promise<unknown> } };
  }
).crypto;

// Only on a host without these parts: on desktop the calls below would reach a real tray and keyboard hook.
async function probe() {
  const canvas = document.createElement("canvas");
  return {
    edition: runtime.edition,
    features: [...runtime.features],
    web: {
      gpu: "gpu" in navigator,
      webgpuContext: canvas.getContext("webgpu") === null ? null : "context",
      getGamepads: "getGamepads" in navigator,
    },
    tray: { available: appTray.available, set: errorName(() => appTray.set({ tooltip: "x" })) },
    hotkeys: {
      available: appHotkeys.available,
      setBindings: errorName(() =>
        appHotkeys.setBindings([{ id: "x", chord: { buttons: [{ device: 0, code: 0x7b }] } }]),
      ),
      captureOnce: await rejectionName(() => appHotkeys.captureOnce()),
    },
    notifications: {
      available: (await appNotifications.capabilities()).available,
      show: await rejectionName(() => appNotifications.show({ title: "x" })),
    },
    pickers: ["showOpenFilePicker", "showSaveFilePicker", "showDirectoryPicker"].filter((name) => name in globalThis),
    gpuModule: {
      layout: struct("Probe", { v: wgsl.vec4(wgsl.f32) }).size,
      timer: errorName(() => new GpuTimer(noDevice)),
      readBuffer: await rejectionName(() => readBuffer(noDevice, {} as GPUBuffer)),
      readTexture: await rejectionName(() => readTexture(noDevice, {} as GPUTexture)),
    },
    gamepads: gamepads.available,
    network: errorName(() => network.type),
    keyPairs: await Promise.all(
      (
        [
          [{ name: "Ed25519" }, ["sign"]],
          [{ name: "X25519" }, ["deriveBits"]],
          [{ name: "ECDSA", namedCurve: "P-256" }, ["sign"]],
          [{ name: "ECDH", namedCurve: "P-384" }, ["deriveBits"]],
          [{ name: "ML-KEM-768" }, ["decapsulateBits"]],
          [{ name: "ML-DSA-65" }, ["sign"]],
        ] satisfies [object, string[]][]
      ).map(([algorithm, usages]) => rejectionName(() => subtle.generateKey(algorithm, false, usages))),
    ),
  };
}

async function adapter() {
  if (!("gpu" in navigator)) return "no navigator.gpu";
  return (await navigator.gpu.requestAdapter()) === null ? null : "adapter";
}

const state = {
  edition: runtime.edition,
  result: null as string | null,
  fileClicks: 0,
  start(which: "probe" | "adapter") {
    void (which === "probe" ? probe() : adapter()).then(
      (value) => (state.result = JSON.stringify({ value })),
      (error: unknown) => (state.result = JSON.stringify({ failed: String(error) })),
    );
  },
};
Object.assign(globalThis, { __SK_TEST_EDITIONS__: state });

createApp({
  render: () => [
    h("div", { id: "ready" }, "editions"),
    h("input", { id: "file", type: "file", onClick: () => state.fileClicks++ }),
  ],
}).mount();
