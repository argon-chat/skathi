import { test } from "bun:test";
import { dlopen, FFIType } from "bun:ffi";
import { readFileSync } from "node:fs";
import { launch, needs, POLL_MS, readPng, type SkApp, WINDOWS } from "../src/index";

type Reason = string | null;

export async function usesWarp(app: SkApp): Promise<boolean> {
  return WINDOWS && (await app.eval("__sk_std.diagnostics.context().gpu?.software")) === true;
}

export function requires(reason: Reason, run = test) {
  return (name: string, body: () => void | Promise<void>, timeout?: number) => {
    if (reason) test.skip(`${name} [${reason}]`, body);
    else if (timeout === undefined) run(name, body);
    else run(name, body, timeout);
  };
}

async function probe<T>(fixture: string, check: (app: SkApp) => Promise<T>, env: Record<string, string> = {}) {
  const app = await launch({
    app: `packages/test/fixtures/${fixture}/src/main.ts`,
    label: `probe-${fixture}`,
    window: [360, 240],
    env,
  });
  try {
    return await check(app);
  } finally {
    await app.close();
  }
}

async function untilReady(read: () => Promise<Reason>): Promise<string> {
  const deadline = Date.now() + 15_000;
  do {
    const value = await read();
    if (value !== null) return value;
    await Bun.sleep(POLL_MS);
  } while (Date.now() < deadline);
  throw new Error("The capability probe did not settle. Check the probe host log.");
}

type GpuRequest = {
  backend?: "vulkan";
  highPerformance?: boolean;
  features?: string[];
  timestamps?: boolean;
};

const devices = new Map<string, Promise<Reason>>();

export function webgpu(request: GpuRequest = {}): Promise<Reason> {
  const key = JSON.stringify(request);
  let result = devices.get(key);
  if (!result) {
    result = probeGpu(request);
    devices.set(key, result);
  }
  return result;
}

async function probeGpu(request: GpuRequest): Promise<Reason> {
  if (!(await needs("webgpu"))) return "host built without WebGPU";
  if (request.backend === "vulkan" && process.platform === "darwin") return "host built without Vulkan";
  // Shared DX12 selects the renderer's adapter by LUID. Vulkan blob tests open an independent device.
  const env: Record<string, string> = request.backend ? { SK_GPU_SHARED: "0", SK_GPU_BACKEND: request.backend } : {};
  const backend = request.backend ?? (WINDOWS ? "renderer DX12" : "native WebGPU");
  return probe(
    "events",
    async (app) => {
      await app.eval(`globalThis.__probe = null;
      (async () => {
        const options = ${JSON.stringify(request)};
        const adapter = await navigator.gpu.requestAdapter(options.highPerformance ? {powerPreference:"high-performance"} : {});
        if (!adapter) return "no adapter";
        const requiredFeatures = options.features ?? [];
        for (const name of requiredFeatures) if (!adapter.features.has(name)) return "missing " + name;
        if (options.timestamps && adapter.features.has("timestamp-query")) requiredFeatures.push("timestamp-query");
        const device = await adapter.requestDevice({requiredFeatures});
        device.destroy();
        return "";
      })().then(v => globalThis.__probe = v, e => globalThis.__probe = "error: " + e); 0`);
      const status = await untilReady(() => app.eval("globalThis.__probe"));
      if (status.startsWith("error:")) throw new Error(`${backend} probe ${status}`);
      return status ? `${backend}: ${status}` : null;
    },
    env,
  );
}

let video: Promise<Reason> | undefined;

export function videoBridge(): Promise<Reason> {
  if (!WINDOWS) return Promise.resolve(null);
  // Opening the fixture's MP4 makes Media Foundation acquire ensure_renderer_d3d11_device.
  return (video ??= probe("paint-only", async (app) => {
    const deadline = Date.now() + 15_000;
    do {
      const playing = await app.eval(
        "(() => {const v = document.getElementById('vid'); return v.readyState >= 2 && v.currentTime > 0})()",
      );
      if (playing) return null;
      const failure = readFileSync(app.hostLog, "utf8")
        .split("\n")
        .find((line) => line.includes("D3D11On12") && line.includes("0x887A0004"));
      if (failure) {
        console.info(failure.trim());
        return "D3D11On12 video bridge unavailable (DXGI_ERROR_UNSUPPORTED)";
      }
      await Bun.sleep(POLL_MS);
    } while (Date.now() < deadline);
    // Let the media specs report any other playback failure.
    return null;
  }));
}

let composition: Promise<Reason> | undefined;

export function printWindow(): Promise<Reason> {
  if (!WINDOWS) return Promise.resolve(null);
  return (composition ??= probe("backdrop", async (app) => {
    await app.eval(`document.getElementById("solid").style.background = "#15c875";
      globalThis.__painted = false;
      requestAnimationFrame(() => requestAnimationFrame(() => {globalThis.__painted = true})); 0`);
    await untilReady(async () => ((await app.eval("__painted")) ? "ready" : null));
    for (const backend of ["render_to_image", "print_window"]) {
      const shot = await app.send("screenshot", { backend });
      const pixel = readPng(shot.path).at(
        Math.round(20 * shot.scale + shot.clientX),
        Math.round(20 * shot.scale + shot.clientY),
      );
      if (pixel.every((v, i) => Math.abs(v - [21, 200, 117][i]!) <= 8)) continue;
      if (backend === "render_to_image") throw new Error(`The probe did not paint its sentinel (${pixel})`);
      return `PrintWindow missed the composed sentinel (${pixel})`;
    }
    return null;
  }));
}

export function audioEndpoints(input = true): Reason {
  if (!WINDOWS) return null;
  const winmm = dlopen("winmm.dll", {
    waveInGetNumDevs: { args: [], returns: FFIType.u32 },
    waveOutGetNumDevs: { args: [], returns: FFIType.u32 },
  });
  try {
    if (input && !winmm.symbols.waveInGetNumDevs()) return "no active audio input endpoint";
    if (!winmm.symbols.waveOutGetNumDevs()) return "no active audio output endpoint";
    return null;
  } finally {
    winmm.close();
  }
}
