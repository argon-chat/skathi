import { attr } from "../../../packages/cli/effects/redslangc";
import { parameters, type Target } from "./layout";

export type Slots = Record<string, number>;

export function slotProbe(layout: string) {
  const names: string[] = [];
  for (const [, group, members] of layout.matchAll(/^enum\s+(\w+)\s*:\s*uint\s*\{([^}]*)\}/gm)) {
    for (const item of members!.split(",")) {
      if (!item.trim()) continue;
      const member = /^\s*(\w+)\s*=/.exec(item)?.[1];
      if (!member) throw new Error(`${group}: give every binding slot an explicit value`);
      names.push(`${group}.${member}`);
    }
  }
  if (!names.length) throw new Error("Missing renderer binding slots");
  // Reflection omits enum initializers. Have Slang evaluate them in attributes.
  const source = [
    "[__AttributeUsage(_AttributeTargets.Var)] struct SlotAttribute { int value; };",
    "cbuffer ProbeSlots {",
    ...names.map((name, i) => `    [Slot(int(${name}))] float s${i};`),
    "};",
  ].join("\n");
  function read(json: Record<string, unknown>, target: Target) {
    const fields = parameters(json, target).find((p) => p.name === "ProbeSlots")?.type?.elementType?.fields;
    return names.map((name, i) => {
      const field = fields?.[i];
      const index = attr(field?.userAttribs, "Slot")?.arguments[0];
      if (field?.name !== `s${i}` || typeof index !== "number" || index < 0 || !Number.isInteger(index)) {
        throw new Error(`${target}: cannot reflect slot ${name}`);
      }
      return index;
    });
  }
  return {
    source,
    reflect(json: Record<string, unknown>): Slots {
      const hlsl = read(json, "hlsl");
      const metal = read(json, "metal");
      return Object.fromEntries(
        names.map((name, i) => {
          if (hlsl[i] !== metal[i]) throw new Error(`Binding slot ${name} differs between HLSL and Metal`);
          return [name, hlsl[i]!];
        }),
      );
    },
  };
}

const instances: Record<string, [string, string, string]> = {
  quad: ["quads", "Quad", "QuadInputIndex.Quads"],
  shadow: ["shadows", "Shadow", "ShadowInputIndex.Shadows"],
  underline: ["underlines", "Underline", "UnderlineInputIndex.Underlines"],
  path_tile: ["path_tiles", "PathTile", "PathTileInputIndex.Tiles"],
  vn_mesh: ["meshes", "VnMesh", "VnMeshInputIndex.Meshes"],
  monochrome_sprite: ["sprites", "MonochromeSprite", "SpriteInputIndex.Sprites"],
  subpixel_sprite: ["sprites", "SubpixelSprite", "SpriteInputIndex.Sprites"],
  polychrome_sprite: ["sprites", "PolychromeSprite", "SpriteInputIndex.Sprites"],
  surface: ["surfaces", "SurfaceBounds", "SurfaceInputIndex.Surfaces"],
  native_view: ["native_views", "SurfaceBounds", "SurfaceInputIndex.Surfaces"],
  vn_layer: ["layers", "VnLayer", "VnLayerInputIndex.Layers"],
  vn_underlay: ["underlays", "VnUnderlay", "BackdropInputIndex.Instances"],
  effects: ["effect_quads", "EffectQuad", "BackdropInputIndex.Instances"],
  blur_rect: ["blur_rects", "BackdropBlurRect", "BackdropInputIndex.Instances"],
};

export function verifyBindings(slots: Slots, json: Record<string, unknown>, target: Target, primitive: string) {
  const remaining = new Map(parameters(json, target).map((p) => [p.name, p]));
  const metal = target === "metal";
  const sprite = primitive.endsWith("_sprite");
  const prefix = `${primitive}.${target}`;
  function check(name: string, slot: string, kind: string, group?: string, record?: string) {
    const p = remaining.get(name);
    const binding = p?.binding ?? p?.bindings?.find((b) => b.kind === kind);
    const space = group ? slots[group] : 0;
    if (
      slots[slot] === undefined ||
      !binding ||
      binding.kind !== kind ||
      binding.index !== slots[slot] ||
      (binding.space ?? 0) !== space
    ) {
      throw new Error(
        `${prefix} ${name}: expected ${group ? group + "/" : ""}${slot} (${kind} ${slots[slot]}), got ${JSON.stringify(binding)}`,
      );
    }
    if (record && (p?.type?.baseShape !== "structuredBuffer" || p.type.resultType?.name !== record)) {
      throw new Error(`${prefix} ${name}: expected StructuredBuffer<${record}>`);
    }
    remaining.delete(name);
  }
  function wgsl() {
    const global = (name: string, slot: string) => check(name, slot, "descriptorTableSlot", "WgpuGroup.Globals");
    const instance = (name: string, slot: string) => check(name, slot, "descriptorTableSlot", "WgpuGroup.Instances");
    const texture = (name: string, slot: string) => check(name, slot, "descriptorTableSlot", "WgpuGroup.Textures");
    if (primitive === "hdr_output") {
      global("HdrOutput", "WgpuOutput.Params");
      global("hdr_scene", "WgpuOutput.Scene");
      return;
    }
    if (primitive === "blur") {
      global("processed", "WgpuTexture.Source");
      global("clamp_sampler", "WgpuTexture.Sampler");
      return;
    }
    global("globals", "WgpuFrame.Globals");
    if (primitive === "surface") {
      instance("surface_locals", "WgpuInstance.Data");
      instance("y_texture", "WgpuInstance.YTexture");
      instance("cb_cr_texture", "WgpuInstance.CbCrTexture");
      instance("surface_sampler", "WgpuInstance.Sampler");
      return;
    }
    if (primitive === "vn_drawing") {
      global("glyph_gamma", "WgpuFrame.Gamma");
      instance("items", "WgpuDrawing.Items");
      instance("parts", "WgpuDrawing.Parts");
      instance("glyphs", "WgpuDrawing.Glyphs");
      instance("chunks", "WgpuDrawing.Chunks");
      instance("views", "WgpuDrawing.Views");
      texture("glyph_texture", "WgpuDrawingTexture.Glyphs");
      texture("drawing_sampler", "WgpuDrawingTexture.Sampler");
      for (let i = 0; i < 4; ++i) texture(`image${i}`, `WgpuDrawingTexture.Image${i}`);
      return;
    }
    instance("words", "WgpuInstance.Data");
    if (sprite) global("glyph_gamma", "WgpuFrame.Gamma");
    if (sprite || primitive === "vn_underlay") {
      texture("atlas_texture", "WgpuTexture.Source");
      texture("atlas_sampler", "WgpuTexture.Sampler");
    } else if (primitive === "vn_layer") {
      texture("layer_source", "WgpuTexture.Source");
      texture("layer_sampler", "WgpuTexture.Sampler");
      check("mask_source", "WgpuTexture.Source", "descriptorTableSlot", "WgpuGroup.Mask");
    } else if (primitive === "effects" || primitive === "blur_rect") {
      texture("clamp_sampler", "WgpuTexture.Sampler");
      if (primitive === "effects") texture("content", "WgpuTexture.Content");
      else {
        texture("processed", "WgpuTexture.Source");
        texture("backdrop_page", "WgpuTexture.Page");
      }
    }
  }
  function native() {
    const buffer = (name: string, slot: string, record?: string) =>
      check(name, slot, metal ? "constantBuffer" : "shaderResource", undefined, record);
    const texture = (name: string, slot: string) => check(name, slot, "shaderResource");
    if (primitive === "hdr_output") {
      check("HdrOutput", "D3dConstant.Batch", "constantBuffer");
      texture("hdr_scene", "D3dResource.Texture");
      return;
    }
    if (!metal) {
      check("globals", "D3dConstant.Globals", "constantBuffer");
      check("BatchParams", "D3dConstant.Batch", "constantBuffer");
    }
    if (primitive === "vn_drawing") {
      const slot = (own: string, shared: string) => (metal ? `VnDrawingInputIndex.${own}` : `D3dResource.${shared}`);
      buffer("items", slot("Items", "Instances"));
      buffer("parts", slot("Parts", "PathPaints"), "VnDrawPart");
      buffer("glyphs", slot("Glyphs", "TextBackgrounds"), "VnDrawGlyph");
      buffer("chunks", slot("Chunks", "PathCurves"), "VnDrawChunk");
      buffer("views", slot("Views", "Segments"), "VnDrawView");
      texture("glyph_texture", slot("GlyphTexture", "Texture"));
      const images = ["Mask", "Content", "History", "Page"];
      for (const [i, shared] of images.entries()) texture(`image${i}`, slot(`Image${i}`, shared));
      if (metal) buffer("Viewport", "VnDrawingInputIndex.ViewportSize");
      else check("drawing_sampler", "NativeSampler.Clamp", "samplerState");
    } else if (primitive !== "blur") {
      const instance = instances[primitive];
      if (!instance) throw new Error(`${prefix}: missing instance layout`);
      const [name, record, slot] = instance;
      buffer(name, metal ? slot : "D3dResource.Instances", record);
      if (metal) {
        const group = slot.split(".")[0]!;
        buffer("Viewport", group + ".ViewportSize");
        if (slots[group + ".Vertices"] !== undefined && primitive !== "native_view")
          buffer("unit_vertices", group + ".Vertices");
      }
    }
    if (sprite || primitive === "vn_underlay") {
      if (metal && sprite) buffer("AtlasSize", "SpriteInputIndex.AtlasTextureSize");
      texture(
        "atlas_texture",
        metal ? (sprite ? "SpriteInputIndex.AtlasTexture" : "BackdropTextureIndex.Processed") : "D3dResource.Texture",
      );
      if (!metal) check("atlas_sampler", sprite ? "NativeSampler.Atlas" : "NativeSampler.Clamp", "samplerState");
    } else if (primitive === "path_tile") {
      buffer("path_curves", metal ? "PathTileInputIndex.Curves" : "D3dResource.PathCurves", "PathCurve");
      buffer("path_paints", metal ? "PathTileInputIndex.Paints" : "D3dResource.PathPaints", "PathPaint");
    } else if (primitive === "vn_mesh") {
      buffer("mesh_points", metal ? "VnMeshInputIndex.Points" : "D3dResource.PathCurves", "VnMeshPoint");
    } else if (primitive === "vn_layer") {
      buffer("segments", metal ? "VnLayerInputIndex.Segments" : "D3dResource.Segments");
      buffer(
        "text_backgrounds",
        metal ? "VnLayerInputIndex.TextBackgrounds" : "D3dResource.TextBackgrounds",
        "VnTextBackground",
      );
      texture("layer_source", metal ? "VnLayerInputIndex.Texture" : "D3dResource.Texture");
      texture("mask_source", metal ? "VnLayerInputIndex.MaskTexture" : "D3dResource.Mask");
      if (!metal) check("layer_sampler", "NativeSampler.Clamp", "samplerState");
    } else if (primitive === "surface") {
      texture("y_texture", "SurfaceInputIndex.YTexture");
      texture("cb_cr_texture", "SurfaceInputIndex.CbCrTexture");
    } else if (primitive === "effects") {
      texture("content", metal ? "BackdropTextureIndex.Content" : "D3dResource.Content");
      check("clamp_sampler", "NativeSampler.Clamp", "samplerState");
    } else if (primitive === "blur_rect" || primitive === "blur") {
      texture("processed", metal ? "BackdropTextureIndex.Processed" : "D3dResource.Texture");
      if (primitive === "blur_rect") {
        buffer("segments", metal ? "BackdropInputIndex.Segments" : "D3dResource.Segments");
        texture("backdrop_page", metal ? "BackdropTextureIndex.Page" : "D3dResource.Page");
      }
      if (!metal) check("clamp_sampler", "NativeSampler.Clamp", "samplerState");
    }
  }
  if (target === "wgsl") wgsl();
  else native();
  if (remaining.size) throw new Error(`${prefix}: unexpected bindings ${[...remaining.keys()].join(", ")}`);
}
