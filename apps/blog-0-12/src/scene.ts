// The set: generated meshes, their materials, where each piece stands at a moment, and the lights.

type Vec3 = [number, number, number];

export interface Mesh {
  /** Six floats a vertex: position, normal. */
  vertices: number[];
  indices: number[];
}

function mesh(): Mesh {
  return { vertices: [], indices: [] };
}

function vertex(m: Mesh, p: Vec3, n: Vec3): number {
  m.vertices.push(...p, ...n);
  return m.vertices.length / 6 - 1;
}

const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const cross = (a: Vec3, b: Vec3): Vec3 => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
function normalize(a: Vec3): Vec3 {
  const l = Math.hypot(...a) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
}

/** A grid of `cols` x `rows` quads from `at(u, v)`, which gives a position and a normal. */
function grid(m: Mesh, cols: number, rows: number, at: (u: number, v: number) => [Vec3, Vec3]) {
  const first = m.vertices.length / 6;
  for (let j = 0; j <= rows; j++) {
    for (let i = 0; i <= cols; i++) vertex(m, ...at(i / cols, j / rows));
  }
  for (let j = 0; j < rows; j++) {
    for (let i = 0; i < cols; i++) {
      const a = first + j * (cols + 1) + i;
      const b = a + cols + 1;
      m.indices.push(a, b, a + 1, a + 1, b, b + 1);
    }
  }
}

/** A square of half size `half` in the XZ plane, facing +Y. */
export function plane(half: number): Mesh {
  const m = mesh();
  grid(m, 1, 1, (u, v) => [
    [(u * 2 - 1) * half, 0, (v * 2 - 1) * half],
    [0, 1, 0],
  ]);
  return m;
}

export function sphere(): Mesh {
  const m = mesh();
  grid(m, 96, 48, (u, v) => {
    const a = u * Math.PI * 2;
    const b = v * Math.PI;
    const n: Vec3 = [Math.sin(b) * Math.cos(a), Math.cos(b), Math.sin(b) * Math.sin(a)];
    return [n, n];
  });
  return m;
}

/** A (2, 3) torus knot about 2 across, in the XY plane. */
export function torusKnot(): Mesh {
  const m = mesh();
  const tube = 0.17;
  const curve = (t: number): Vec3 => {
    const r = 2 + Math.cos(3 * t);
    return [0.3 * r * Math.cos(2 * t), 0.3 * r * Math.sin(2 * t), 0.3 * Math.sin(3 * t)];
  };
  grid(m, 32, 480, (u, v) => {
    const t = v * Math.PI * 2;
    const c = curve(t);
    const tangent = normalize(sub(curve(t + 1e-3), c));
    const side = normalize(cross(tangent, c));
    const normal = cross(side, tangent);
    const a = u * Math.PI * 2;
    const n = normalize([
      normal[0] * Math.cos(a) + side[0] * Math.sin(a),
      normal[1] * Math.cos(a) + side[1] * Math.sin(a),
      normal[2] * Math.cos(a) + side[2] * Math.sin(a),
    ]);
    return [[c[0] + n[0] * tube, c[1] + n[1] * tube, c[2] + n[2] * tube], n];
  });
  return m;
}

/** A cube of half size 1 with edges rounded to `radius`. */
export function roundedBox(radius: number): Mesh {
  const m = mesh();
  const inner = 1 - radius;
  const axes: [Vec3, Vec3, Vec3][] = [
    [
      [1, 0, 0],
      [0, 0, -1],
      [0, 1, 0],
    ],
    [
      [-1, 0, 0],
      [0, 0, 1],
      [0, 1, 0],
    ],
    [
      [0, 1, 0],
      [1, 0, 0],
      [0, 0, -1],
    ],
    [
      [0, -1, 0],
      [1, 0, 0],
      [0, 0, 1],
    ],
    [
      [0, 0, 1],
      [1, 0, 0],
      [0, 1, 0],
    ],
    [
      [0, 0, -1],
      [-1, 0, 0],
      [0, 1, 0],
    ],
  ];
  for (const [n, s, t] of axes) {
    grid(m, 24, 24, (u, v) => {
      const q: Vec3 = [0, 1, 2].map((k) => n[k]! + s[k]! * (u * 2 - 1) + t[k]! * (v * 2 - 1)) as Vec3;
      const core = q.map((x) => Math.max(-inner, Math.min(inner, x))) as Vec3;
      const dir = normalize(sub(q, core));
      return [[core[0] + dir[0] * radius, core[1] + dir[1] * radius, core[2] + dir[2] * radius], dir];
    });
  }
  return m;
}

/** A round brilliant: table at the top, a crown, the girdle of radius 1, and the pavilion down to a point. */
export function gem(): Mesh {
  const m = mesh();
  const sides = 16;
  const ring = (r: number, y: number, turn: number) =>
    Array.from({ length: sides }, (_, i): Vec3 => {
      const a = ((i + turn) / sides) * Math.PI * 2;
      return [r * Math.cos(a), y, r * Math.sin(a)];
    });
  const table = ring(0.56, 0.34, 0.5);
  const girdle = ring(1, 0, 0);
  const tableCentre: Vec3 = [0, 0.34, 0];
  const culet: Vec3 = [0, -0.86, 0];
  const face = (a: Vec3, b: Vec3, c: Vec3) => {
    let n = normalize(cross(sub(b, a), sub(c, a)));
    const centre: Vec3 = [(a[0] + b[0] + c[0]) / 3, (a[1] + b[1] + c[1]) / 3 + 0.2, (a[2] + b[2] + c[2]) / 3];
    if (dot(n, centre) < 0) n = [-n[0], -n[1], -n[2]];
    m.indices.push(vertex(m, a, n), vertex(m, b, n), vertex(m, c, n));
  };
  for (let i = 0; i < sides; i++) {
    const j = (i + 1) % sides;
    face(tableCentre, table[i]!, table[j]!);
    face(table[i]!, girdle[j]!, table[j]!);
    face(table[i]!, girdle[i]!, girdle[j]!);
    face(girdle[i]!, girdle[j]!, culet);
  }
  return m;
}

export const MESHES = {
  floor: plane(200),
  panel: plane(1),
  sphere: sphere(),
  knot: torusKnot(),
  box: roundedBox(0.22),
  gem: gem(),
};
export type MeshName = keyof typeof MESHES;

export interface Material {
  base: [number, number, number];
  roughness: number;
  metal?: number;
  glass?: number;
  ior?: number;
  tiles?: boolean;
  emission?: [number, number, number];
}

export const ORB_A: [number, number, number] = [80, 8, 45];
export const ORB_B: [number, number, number] = [7, 38, 80];
export const SOFTBOX: [number, number, number] = [9, 8.6, 8.2];

export const MATERIALS = {
  floor: { base: [0.5, 0.5, 0.5], roughness: 0.3, tiles: true },
  chrome: { base: [0.96, 0.95, 0.93], roughness: 0.02, metal: 1 },
  gold: { base: [1, 0.74, 0.34], roughness: 0.3, metal: 1 },
  glass: { base: [0.78, 0.55, 1], roughness: 0, glass: 1, ior: 1.9 },
  bulb: { base: [0.97, 0.97, 0.97], roughness: 0, glass: 1, ior: 1.45 },
  clay: { base: [0.66, 0.56, 0.84], roughness: 0.7 },
  plastic: { base: [0.85, 0.1, 0.16], roughness: 0.14 },
  orbA: { base: [0, 0, 0], roughness: 1, emission: ORB_A },
  orbB: { base: [0, 0, 0], roughness: 1, emission: ORB_B },
  softbox: { base: [0, 0, 0], roughness: 1, emission: SOFTBOX },
} satisfies Record<string, Material>;
export type MaterialName = keyof typeof MATERIALS;

/** A row-major 3x4 transform. */
export type Transform = [
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
];

/** Rotation about Y by `yaw`, then about X by `pitch`, scaled by `s`, moved to `at`. */
export function transform(at: Vec3, s: number | Vec3, yaw = 0, pitch = 0): Transform {
  const [sx, sy, sz] = typeof s === "number" ? [s, s, s] : s;
  const cy = Math.cos(yaw);
  const sny = Math.sin(yaw);
  const cp = Math.cos(pitch);
  const sp = Math.sin(pitch);
  return [
    cy * sx,
    sny * sp * sy,
    sny * cp * sz,
    at[0],
    0,
    cp * sy,
    -sp * sz,
    at[1],
    -sny * sx,
    cy * sp * sy,
    cy * cp * sz,
    at[2],
  ];
}

export interface Piece {
  mesh: MeshName;
  material: MaterialName;
  /** Exact sphere normals, for the meshes that stand for a sphere. */
  sphere?: boolean;
  /** False for glass and the lights, which shadow rays pass through. */
  shadow?: boolean;
  at: (t: number) => Transform;
}

/** One turn of everything that moves, in seconds. */
export const PERIOD = 10;

/** Each coloured light is a small glowing core in a glass ball. */
export const ORB_RADIUS = 0.07;
const BULB_RADIUS = 0.24;
const orbit = (t: number, phase: number, radius: number): Transform => {
  const a = (t / PERIOD) * Math.PI * 2 + phase;
  return transform([Math.cos(a) * 1.55, radius, Math.sin(a) * 1.55 + 0.2], radius);
};
const bob = (t: number, phase: number) => 0.16 * Math.sin((t / PERIOD) * Math.PI * 4 + phase);
export const orbA = (t: number): Vec3 => [-1.45, 1.2 + bob(t, 0), 1.5];
export const orbB = (t: number): Vec3 => [1.25, 1.45 + bob(t, 2), -1.05];

/** The softbox above the set, facing down: centre and half edges. */
export const BOX = { centre: [0.4, 5.2, 1.2] as Vec3, u: [1.8, 0, 0] as Vec3, v: [0, 0, 1.1] as Vec3 };

export const PIECES: Piece[] = [
  { mesh: "floor", material: "floor", at: () => transform([0, 0, 0], 1) },
  { mesh: "sphere", material: "chrome", sphere: true, at: () => transform([0, 1, 0], 1) },
  { mesh: "knot", material: "gold", at: (t) => transform([-3.05, 1.1, 0.1], 0.85, (t / PERIOD) * Math.PI * 2, 0.2) },
  { mesh: "gem", material: "glass", shadow: false, at: () => transform([2.75, 0.75 * 0.34, 0.85], 0.75, 0.3, Math.PI) },
  { mesh: "box", material: "clay", at: () => transform([2.1, 0.62, -1.9], 0.62, 0.45) },
  { mesh: "sphere", material: "plastic", sphere: true, at: (t) => orbit(t, 0.9, 0.34) },
  { mesh: "sphere", material: "chrome", sphere: true, at: (t) => orbit(t, 0.9 + Math.PI, 0.4) },
  { mesh: "sphere", material: "orbA", sphere: true, shadow: false, at: (t) => transform(orbA(t), ORB_RADIUS) },
  { mesh: "sphere", material: "orbB", sphere: true, shadow: false, at: (t) => transform(orbB(t), ORB_RADIUS) },
  { mesh: "sphere", material: "bulb", sphere: true, shadow: false, at: (t) => transform(orbA(t), BULB_RADIUS) },
  { mesh: "sphere", material: "bulb", sphere: true, shadow: false, at: (t) => transform(orbB(t), BULB_RADIUS) },
  {
    mesh: "panel",
    material: "softbox",
    shadow: false,
    at: () => transform(BOX.centre, [BOX.u[0], 1, BOX.v[2]], 0, Math.PI),
  },
];
