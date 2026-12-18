import { BUILTIN_EFFECTS } from "../../../packages/cli/effects/compile";

export interface Stages {
  module: string;
  vertex: string;
  fragment: string;
}

export interface Program {
  name: string;
  d3d12?: Stages;
  metal?: Stages;
  wgpu?: Stages;
}

const native = (name: string, module = "main", vertex = name): Stages => ({
  module,
  vertex: `${vertex}_vertex`,
  fragment: `${name}_fragment`,
});

const wgsl = (name: string, module = "main", vertex = name): Stages => ({
  module,
  vertex: `vs_${vertex}`,
  fragment: `fs_${name}`,
});

function primitive(name: string, wgslName = name, module = "main"): Program {
  return { name, d3d12: native(name), metal: native(name), wgpu: wgsl(wgslName, module) };
}

function fullscreen(name: string): Program {
  return { name, metal: native(name, "main", "backdrop_pass"), wgpu: wgsl(name, "blur", "blur_pass") };
}

function effect(name: string): Program {
  const fragment = BUILTIN_EFFECTS.includes(name) ? "effect_fragment" : `${name}_fragment`;
  const module = BUILTIN_EFFECTS.includes(name) ? name : "effects";
  const stages = { module, vertex: "effect_vertex", fragment };
  return {
    name,
    d3d12: stages,
    metal: stages,
    wgpu: { module, vertex: "vs_effect", fragment: module === "effects" ? `fs_${name}` : fragment },
  };
}

export const programs: readonly Program[] = [
  primitive("quad"),
  primitive("shadow"),
  primitive("underline"),
  primitive("path_tile"),
  primitive("monochrome_sprite", "mono_sprite"),
  primitive("polychrome_sprite", "poly_sprite"),
  {
    name: "subpixel_sprite",
    d3d12: native("subpixel_sprite"),
    wgpu: wgsl("subpixel_sprite", "subpixel"),
  },
  { name: "surface", metal: native("surface"), wgpu: wgsl("surface") },
  { name: "native_view", metal: native("native_view") },
  primitive("vn_layer", "vn_layer", "layer"),
  primitive("vn_underlay", "vn_underlay", "backdrop"),
  primitive("blur_rect", "blur_rect", "backdrop"),
  ...["blur_downsample", "blur_upsample", "backdrop_linear"].map((name) => ({
    ...fullscreen(name),
    d3d12: native(name),
  })),
  // D3D12 selects extended range through GlobalParams on the same pipeline.
  fullscreen("blur_downsample_extended"),
  fullscreen("blur_upsample_extended"),
  {
    name: "blur_rect_extended",
    metal: native("blur_rect_extended", "main", "blur_rect"),
    wgpu: wgsl("blur_rect_extended", "backdrop", "blur_rect"),
  },
  fullscreen("frame_copy"),
  { name: "vn_light_limit", metal: native("vn_light_limit", "main", "backdrop_pass") },
  { name: "hdr_output", d3d12: native("hdr_output", "hdr"), wgpu: wgsl("hdr_output", "hdr") },
  ...["punch", "content", ...BUILTIN_EFFECTS].map(effect),
];

export interface WgpuVariant {
  name: string;
  modules: readonly string[];
  /** Paths relative to gpui_renderer_wgpu/src. */
  files: readonly string[];
  preamble: string;
}

function transport(name: "storage" | "webgl", extra?: "subpixel" | "backdrop" | "layer"): WgpuVariant {
  const files = ["shaders.wgsl", `shaders_${name}.wgsl`, "shaders_decode.wgsl"];
  if (extra) files.push(extra === "layer" ? "shaders_vn_layer.wgsl" : `shaders_${extra}.wgsl`);
  return {
    name: extra ? `${name}_${extra}` : name,
    modules: extra ? ["main", extra] : ["main"],
    files: files.map((file) => `wgpu_renderer/reference/${file}`),
    preamble: extra === "subpixel" ? "enable dual_source_blending;\n" : "",
  };
}

function standalone(name: string, file: string): WgpuVariant {
  return { name, modules: [name], files: [file], preamble: "" };
}

export const wgpuVariants: readonly WgpuVariant[] = [
  transport("storage"),
  transport("webgl"),
  transport("storage", "subpixel"),
  transport("webgl", "subpixel"),
  transport("storage", "backdrop"),
  transport("storage", "layer"),
  standalone("blur", "wgpu_renderer/reference/shaders_blur.wgsl"),
  standalone("effects", "wgpu_renderer/reference/shaders_effects.wgsl"),
  standalone("hdr", "wgpu_renderer/reference/hdr_output.wgsl"),
  ...BUILTIN_EFFECTS.map((name) => standalone(name, `../effects/${name}.wgsl`)),
];
