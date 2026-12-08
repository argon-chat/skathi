import { GpuTimer, loadShader } from "skathi:gpu";
import presentShader from "./shaders/present.slang";
import traceShader from "./shaders/trace.slang";
import { BOX, MATERIALS, MESHES, ORB_RADIUS, PIECES, orbA, orbB, type MaterialName, type Material } from "./scene";

export interface Settings {
  shadows: boolean;
  reflections: boolean;
  gi: boolean;
  bounces: number;
  /** Where the plain image ends and the traced one begins, 0..1 across. */
  split: number;
  moving: boolean;
}

/** Instance masks: shadow rays only see `SOLID`. */
const SOLID = 1;
const SEE_THROUGH = 2;
/** Paths per pixel a frame, still and moving. */
const PATHS = { still: 8, moving: 16 };
/** While things move, a pixel averages this many frames at most, so nothing smears for long. */
const MOVING_HISTORY = 8;

const SUN = normalize([-0.62, 0.42, 0.66]);
const EYE = [0, 1.5, 7.6];
const TARGET = [0, 0.85, 0.2];
const FOV = (38 * Math.PI) / 180;

function normalize(v: number[]): [number, number, number] {
  const l = Math.hypot(...v) || 1;
  return [(v[0] ?? 0) / l, (v[1] ?? 0) / l, (v[2] ?? 0) / l];
}
const cross = (a: number[], b: number[]) => [
  (a[1] ?? 0) * (b[2] ?? 0) - (a[2] ?? 0) * (b[1] ?? 0),
  (a[2] ?? 0) * (b[0] ?? 0) - (a[0] ?? 0) * (b[2] ?? 0),
  (a[0] ?? 0) * (b[1] ?? 0) - (a[1] ?? 0) * (b[0] ?? 0),
];

export class Unsupported extends Error {}

export class Tracer {
  readonly timer: GpuTimer;
  /** Frames averaged into the image so far. */
  samples = 0;
  /** The scene's clock, seconds; it runs while things move. */
  time = 0;
  #moving = false;
  #inFlight = 0;
  #seed = 0;
  #settingsKey = "";
  #built = false;
  #size = [0, 0];
  #traced: GPUBuffer | null = null;
  #plain: GPUBuffer | null = null;
  #traceGroup: GPUBindGroup | null = null;
  #presentGroup: GPUBindGroup | null = null;
  readonly #trace;
  readonly #present;
  readonly #tracePipeline: GPUComputePipeline;
  readonly #presentPipeline: GPURenderPipeline;
  readonly #params = traceShader.structs.Trace.writer();
  readonly #view = presentShader.structs.Present.writer();
  readonly #instances = traceShader.structs.Instance.writer(undefined, { count: PIECES.length });
  readonly #materials = traceShader.structs.Material.writer(undefined, { count: Object.keys(MATERIALS).length });
  readonly #vertices: GPUBuffer;
  readonly #indices: GPUBuffer;
  readonly #tlas: GPUTlas;
  readonly #blas = new Map<string, { blas: GPUBlas; firstIndex: number }>();

  private constructor(
    readonly device: GPUDevice,
    readonly canvas: HTMLCanvasElement,
    readonly context: GPUCanvasContext,
    format: GPUTextureFormat,
  ) {
    this.timer = new GpuTimer(device, { passes: 2 });
    this.#trace = loadShader(device, traceShader);
    this.#present = loadShader(device, presentShader);
    this.#tracePipeline = device.createComputePipeline({
      layout: this.#trace.pipelineLayout,
      compute: this.#trace.compute,
    });
    this.#presentPipeline = device.createRenderPipeline({
      layout: this.#present.pipelineLayout,
      vertex: this.#present.vertex,
      fragment: { ...this.#present.fragment, targets: [{ format }] },
    });

    // Every mesh in one vertex and one index buffer, which the shader reads too; each BLAS takes its
    // range of the indices.
    const vertexCount = Object.values(MESHES).reduce((n, m) => n + m.vertices.length / 6, 0);
    const vertices = new Float32Array(vertexCount * 6);
    const indices: number[] = [];
    let base = 0;
    for (const [name, mesh] of Object.entries(MESHES)) {
      vertices.set(mesh.vertices, base * 6);
      const blas = device.createBlas({
        label: name,
        flags: GPUAccelerationStructureFlags.PREFER_FAST_TRACE,
        triangles: [
          {
            vertexFormat: "float32x3",
            vertexCount,
            indexFormat: "uint32",
            indexCount: mesh.indices.length,
            flags: GPUAccelerationStructureGeometryFlags.OPAQUE,
          },
        ],
      });
      this.#blas.set(name, { blas, firstIndex: indices.length });
      for (const i of mesh.indices) indices.push(base + i);
      base += mesh.vertices.length / 6;
    }
    const usage = GPUBufferUsage.STORAGE | GPUBufferUsage.BLAS_INPUT | GPUBufferUsage.COPY_DST;
    this.#vertices = device.createBuffer({ label: "vertices", size: vertices.byteLength, usage });
    this.#indices = device.createBuffer({ label: "indices", size: indices.length * 4, usage });
    device.queue.writeBuffer(this.#vertices, 0, vertices);
    device.queue.writeBuffer(this.#indices, 0, new Uint32Array(indices));
    this.#tlas = device.createTlas({ label: "scene", maxInstances: PIECES.length });

    const names = Object.keys(MATERIALS) as MaterialName[];
    names.forEach((name, i) => {
      const m: Material = MATERIALS[name];
      this.#materials.at(i).setAll({
        base: [...m.base, m.roughness],
        kind: [m.metal ?? 0, m.glass ?? 0, m.tiles ? 1 : 0, m.ior ?? 1.5],
        emission: [...(m.emission ?? [0, 0, 0]), 0],
      });
    });
    this.#place(0);
  }

  /** Paths averaged into each pixel. */
  get perPixel(): number {
    return this.#moving ? Math.min(this.samples, MOVING_HISTORY + 1) * PATHS.moving : this.samples * PATHS.still;
  }

  /** A tracer on `canvas`; throws `Unsupported` when the GPU cannot trace rays. */
  static async create(canvas: HTMLCanvasElement): Promise<Tracer> {
    const adapter = await navigator.gpu.requestAdapter({ powerPreference: "high-performance" });
    if (!adapter?.features.has("wgpu-ray-query")) {
      throw new Unsupported("This GPU has no ray queries, so there is nothing to trace here.");
    }
    const timed = adapter.features.has("timestamp-query");
    const device = await adapter.requestDevice({
      requiredFeatures: ["wgpu-ray-query", ...(timed ? (["timestamp-query"] as const) : [])],
    });
    const context = canvas.getContext("webgpu");
    if (!context) throw new Unsupported("No WebGPU canvas here.");
    const format = navigator.gpu.getPreferredCanvasFormat();
    context.configure({ device, format, alphaMode: "opaque" });
    return new Tracer(device, canvas, context, format);
  }

  /** Puts every piece where it is at `t`. */
  #place(t: number) {
    PIECES.forEach((piece, i) => {
      const m = piece.at(t);
      const entry = this.#blas.get(piece.mesh);
      if (!entry) return;
      this.#instances.at(i).setAll({
        row0: m.slice(0, 4),
        row1: m.slice(4, 8),
        row2: m.slice(8, 12),
        info: [Object.keys(MATERIALS).indexOf(piece.material), entry.firstIndex, piece.sphere ? 1 : 0, 0],
      });
      this.#tlas.setInstance(i, {
        blas: entry.blas,
        transform: m,
        customData: i,
        mask: piece.shadow === false ? SEE_THROUGH : SOLID,
      });
    });
    this.#instances.upload(this.device);
  }

  #resize() {
    const w = this.canvas.width;
    const h = this.canvas.height;
    if (w === this.#size[0] && h === this.#size[1] && this.#traced) return;
    this.#size = [w, h];
    this.#traced?.destroy();
    this.#plain?.destroy();
    const make = (label: string) =>
      this.device.createBuffer({ label, size: w * h * 16, usage: GPUBufferUsage.STORAGE });
    this.#traced = make("traced");
    this.#plain = make("plain");
    this.#traceGroup = this.#trace.bindGroup("trace", {
      trace: this.#params,
      scene: this.#tlas,
      vertices: this.#vertices,
      indices: this.#indices,
      instances: this.#instances,
      materials: this.#materials,
      traced: this.#traced,
      plain: this.#plain,
    });
    this.#presentGroup = this.#present.bindGroup("present", {
      present: this.#view,
      traced: this.#traced,
      plain: this.#plain,
    });
    this.samples = 0;
  }

  #camera(w: number, h: number) {
    const forward = normalize(TARGET.map((v, i) => v - (EYE[i] ?? 0)));
    const right = normalize(cross(forward, [0, 1, 0]));
    const up = cross(right, forward);
    const half = Math.tan(FOV / 2);
    const focus = Math.hypot(...TARGET.map((v, i) => v - (EYE[i] ?? 0)));
    return {
      eye: [...EYE, 0.015],
      forward: [...forward, focus],
      right: [...right.map((v) => v * half * (w / h)), 0],
      up: [...up.map((v) => v * half), 0],
    };
  }

  /**
   * Renders a frame `dt` seconds after the last one, or nothing while the GPU still has two frames to
   * finish, so the picture never falls behind the clock; returns whether it rendered.
   */
  frame(s: Settings, dt: number): boolean {
    if (this.#inFlight >= 2) return false;
    this.#resize();
    const [w = 1, h = 1] = this.#size;
    const key = `${s.shadows} ${s.reflections} ${s.gi} ${s.bounces}`;
    if (key !== this.#settingsKey) {
      this.#settingsKey = key;
      this.samples = 0;
    }
    if (s.moving !== this.#moving) {
      this.#moving = s.moving;
      this.samples = 0;
    }
    if (s.moving) {
      this.time += dt;
      this.#place(this.time);
    }
    const encoder = this.device.createCommandEncoder();
    // The meshes' BLASes are built once; the TLAS again on every frame something moved.
    if (s.moving || !this.#built) {
      const blas = this.#built ? [] : [...this.#blas.values()];
      encoder.buildAccelerationStructures(
        blas.map((e) => ({
          blas: e.blas,
          triangles: [
            { vertexBuffer: this.#vertices, vertexStride: 24, indexBuffer: this.#indices, firstIndex: e.firstIndex },
          ],
        })),
        [this.#tlas],
      );
      this.#built = true;
    }

    const [orbAt, orbBt] = [orbA(this.time), orbB(this.time)];
    this.#params
      .setAll({
        ...this.#camera(w, h),
        sun: [...SUN, Math.cos((3 * Math.PI) / 180)],
        sunColor: [3.4, 2.5, 1.7, 1],
        orbA: [...orbAt, ORB_RADIUS],
        orbAColor: [...MATERIALS.orbA.emission, 0],
        orbB: [...orbBt, ORB_RADIUS],
        orbBColor: [...MATERIALS.orbB.emission, 0],
        boxCenter: [...BOX.centre, 0],
        boxU: [...BOX.u, 0],
        boxV: [...BOX.v, 0],
        boxColor: [...MATERIALS.softbox.emission, 0],
        frame: [w, h, this.#seed++, s.moving ? Math.min(this.samples, MOVING_HISTORY) : this.samples],
        options: [s.bounces, s.shadows ? 1 : 0, s.reflections ? 1 : 0, s.gi ? 1 : 0],
        render: [s.moving ? PATHS.moving : PATHS.still, 0, 0, 0],
      })
      .upload(this.device);
    const trace = encoder.beginComputePass({ label: "trace", ...this.timer.pass("Trace") });
    trace.setPipeline(this.#tracePipeline);
    trace.setBindGroup(0, this.#traceGroup);
    const [x = 1, y = 1, z = 1] = this.#trace.dispatchSize(w, h);
    trace.dispatchWorkgroups(x, y, z);
    trace.end();
    this.samples++;

    this.#view.setAll({ view: [w, h, s.split * w, 1.2] }).upload(this.device);
    const present = encoder.beginRenderPass({
      label: "present",
      colorAttachments: [{ view: this.context.getCurrentTexture().createView(), loadOp: "clear", storeOp: "store" }],
      ...this.timer.pass("Present"),
    });
    present.setPipeline(this.#presentPipeline);
    present.setBindGroup(0, this.#presentGroup);
    present.draw(3);
    present.end();
    this.timer.resolve(encoder);
    this.device.queue.submit([encoder.finish()]);
    void this.timer.collect();
    this.#inFlight++;
    void this.device.queue.onSubmittedWorkDone().then(() => this.#inFlight--);
    return true;
  }

  destroy() {
    this.timer.destroy();
    this.#traced?.destroy();
    this.#plain?.destroy();
    for (const e of this.#blas.values()) e.blas.destroy();
    this.#tlas.destroy();
    this.#vertices.destroy();
    this.#indices.destroy();
    this.device.destroy();
  }
}
