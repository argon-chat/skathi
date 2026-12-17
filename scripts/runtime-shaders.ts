// The WGSL that redjs and the host compile at run time on the WebGPU device, with DXIL built ahead of time next to
// each file (checked in; see vendor/redjs/redjs/webgpu/src/precompiled.rs for the format). D3D12 runs the DXIL, so
// these shaders work at a forced shader model without a DXC.
//
//   bun scripts/runtime-shaders.ts            rebuild the .dxil files
//   bun scripts/runtime-shaders.ts --check    fail if a .dxil differs from a fresh build
//
//   --compiler <exe>     run this redslangc (or SK_REDSLANGC) instead of the pinned release

import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { resolveCompiler } from "../packages/cli/effects/redslangc";

const REPO = resolve(import.meta.dir, "..");
const FRAGMENT = 2;
const COMPUTE = 4;
const UNFILTERABLE = { sampleType: "unfilterable-float", viewDimension: "2d", multisampled: false };

/** Each shader and the bind group layouts of the pipelines that run it, as the Rust code creates them. */
const SHADERS: { wgsl: string; groups: object[][]; raw?: boolean }[] = [
  {
    wgsl: "vendor/redjs/redjs/webgpu/testdata/fill.wgsl",
    groups: [
      [{ binding: 0, visibility: COMPUTE, buffer: { type: "storage", hasDynamicOffset: false, minBindingSize: 0 } }],
    ],
    raw: true,
  },
  {
    wgsl: "vendor/redjs/redjs/webgpu/shaders/video-copy.wgsl",
    groups: [
      [
        { binding: 0, visibility: FRAGMENT, texture: UNFILTERABLE },
        { binding: 1, visibility: FRAGMENT, buffer: { type: "uniform", hasDynamicOffset: false, minBindingSize: 0 } },
      ],
    ],
  },
  {
    wgsl: "crates/sk-app/src/shared_gpu/canvas-conversion.wgsl",
    groups: [[{ binding: 0, visibility: FRAGMENT, texture: UNFILTERABLE }]],
  },
];

/** What wgpu-hal compiles naga's HLSL with and writes into it; precompiled.rs runs blobs only of these. */
const EXPECTED_FACTS: Record<string, unknown> = {
  "shader-model": "6.0",
  "16-bit-types": false,
  arguments: ["-HV", "2018", "-no-warnings", "-Ges"],
  "restrict-indexing": true,
  "zero-initialize-workgroup-memory": true,
  "force-loop-bounding": true,
};

/** The naga version and binding scheme the host's wgpu has: precompiled.rs runs DXIL of these only. */
function hostNaga(): { naga: string; bindingScheme: number } {
  const source = readFileSync(join(REPO, "vendor/redjs/redjs/webgpu/src/shader_set.rs"), "utf8");
  const naga = /pub const NAGA_VERSION: &str = "([^"]+)";/.exec(source)?.[1];
  const scheme = /pub const BINDING_SCHEME: u32 = (\d+);/.exec(source)?.[1];
  if (!naga || !scheme) throw new Error("shader_set.rs names no NAGA_VERSION or BINDING_SCHEME");
  return { naga, bindingScheme: Number(scheme) };
}

function flag(name: string): string | undefined {
  const index = process.argv.indexOf(`--${name}`);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

type Codegen = Record<string, unknown> & { ok?: boolean; error?: string };

async function codegen(compiler: string, wgsl: string, groups: object[][]): Promise<Codegen> {
  const entries = [...wgsl.matchAll(/@(vertex|fragment)\s+fn\s+(\w+)/g)];
  const fragments = entries.filter((m) => m[1] === "fragment").map((m) => m[2]!);
  const vertex = Object.fromEntries(
    entries.filter((m) => m[1] === "vertex").map((m) => [m[2]!, { fragments, "depth-only": true }]),
  );
  const request = {
    codegen: {
      wgsl,
      backends: ["dxil"],
      layout: { bindGroupLayouts: groups.map((entries) => ({ entries })), immediateSize: 0 },
      capabilities: [],
      subgroups: false,
      vertex,
    },
  };
  const child = Bun.spawn([compiler, "--request", "-"], {
    stdin: new TextEncoder().encode(JSON.stringify(request)),
    stdout: "pipe",
    stderr: "pipe",
    windowsHide: true,
  });
  const [stdout, stderr] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text()]);
  await child.exited;
  try {
    return (JSON.parse(stdout) as { codegen: Codegen }).codegen;
  } catch {
    throw new Error(`${compiler} printed no JSON: ${stderr.trim()}`);
  }
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

async function build(compiler: string, file: string, groups: object[][], raw = false): Promise<Uint8Array> {
  const wgsl = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
  const out = await codegen(compiler, wgsl, groups);
  if (out.ok !== true) throw new Error(`${file}: ${out.error ?? "redslangc could not translate it"}`);
  const facts = (out.targets as Record<string, Record<string, unknown>> | undefined)?.dxil ?? {};
  for (const [name, want] of Object.entries(EXPECTED_FACTS)) {
    if (JSON.stringify(facts[name]) !== JSON.stringify(want)) {
      throw new Error(`${file}: the DXIL has ${name} ${JSON.stringify(facts[name])}, not ${JSON.stringify(want)}`);
    }
  }
  const host = hostNaga();
  if (out.naga !== host.naga || out["binding-scheme"] !== host.bindingScheme) {
    throw new Error(
      `${file}: ${compiler} translates with naga ${String(out.naga)} and binding scheme ` +
        `${String(out["binding-scheme"])}; the host's wgpu has naga ${host.naga} and binding scheme ${host.bindingScheme}`,
    );
  }
  const header = [
    "sk-dxil 2",
    `wgsl-sha256 ${createHash("sha256").update(wgsl).digest("hex")}`,
    `naga ${host.naga}`,
    `binding-scheme ${host.bindingScheme}`,
    "shader-model 6.0",
  ];
  const blobs: Uint8Array[] = [];
  for (const e of out["entry-points"] as { name: string; dxil?: { function: string; code: string }[] }[]) {
    const variants = (e.dxil ?? []).map((b) => ({ function: b.function, code: Buffer.from(b.code, "base64") }));
    const first = variants[0];
    if (!first) throw new Error(`${file}: ${e.name} has no DXIL`);
    if (!variants.every((v) => v.function === first.function && sameBytes(v.code, first.code))) {
      throw new Error(`${file}: ${e.name} has a DXIL variant per fragment stage; precompiled.rs takes one blob`);
    }
    if (first.code.length < 20 || first.code.subarray(4, 20).every((b) => b === 0)) {
      throw new Error(`${file}: the DXC that ${compiler} loaded did not sign the DXIL of ${e.name}`);
    }
    if (!/^\w+$/.test(e.name) || !/^\w+$/.test(first.function)) throw new Error(`${file}: entry ${e.name}`);
    header.push(`entry ${e.name} ${first.function} ${first.code.length}`);
    blobs.push(first.code);
  }
  if (raw) {
    if (blobs.length !== 1) throw new Error(`${file}: raw DXIL requires a single entry point`);
    return blobs[0]!;
  }
  return Buffer.concat([Buffer.from(`${header.join("\n")}\n\n`), ...blobs]);
}

const check = process.argv.includes("--check");
const { path: compiler } = await resolveCompiler({
  named: flag("compiler"),
  log: (line) => console.log(line),
});
const stale: string[] = [];
for (const shader of SHADERS) {
  const source = join(REPO, shader.wgsl);
  const target = source.replace(/\.wgsl$/, ".dxil");
  const built = await build(compiler, source, shader.groups, shader.raw);
  const name = relative(REPO, target).replaceAll("\\", "/");
  if (check) {
    if (!existsSync(target) || !sameBytes(readFileSync(target), built)) stale.push(name);
  } else if (!existsSync(target) || !sameBytes(readFileSync(target), built)) {
    writeFileSync(target, built);
    console.log(`wrote ${name} (${built.length} bytes)`);
  }
}
if (stale.length) {
  console.error(`runtime shaders: stale, run \`bun run runtime-shaders\`: ${stale.join(", ")}`);
  process.exit(1);
}
console.log(`runtime shaders: ${SHADERS.length} up to date`);
