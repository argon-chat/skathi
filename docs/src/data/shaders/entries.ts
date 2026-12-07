import { blend } from "./blend";
import { color } from "./color";
import { ease } from "./ease";
import { light } from "./light";
import { math } from "./math";
import { noise } from "./noise";
import { sample } from "./sample";
import { sdf } from "./sdf";
import { tone } from "./tone";
import { type Category, type Guide } from "./shared";
import { sk } from "./sk";

export const categoryNotes: Readonly<Partial<Record<Category, string>>> = {
  "Built-in effects":
    "CSS functions provided by the runtime for `--shading`. Parameter order, defaults and ranges come from the compiler's reflection of each effect.",
  sk: "The contract every effect is written against: the attributes the compiler reads into the CSS schema, `IEffect`, `EffectInput` and its samplers, `SkTexture`, and the helpers that have always shipped with it. `import sk;`",
  "sk.color":
    "Colours with their encoding in the type: `Color` holds linear-light sRGB with straight alpha, constructors are named after what you hold, and conversions to sRGB, HSL, HSV, HWB, XYZ, Lab, LCH, OKLab and OKLCH follow CSS Color 4. Manipulation, `color-mix()`-style mixing, contrast, ΔE and harmonies; spectral colours from a wavelength or across a rainbow, black-body colour in kelvin, white balance, saturation about luminance and a heat-map ramp. `import sk.color;`",
  "sk.math":
    "The few helpers the other modules share: `SK_PI` and `SK_TAU`, a `floorMod` that wraps negatives upwards, a division that never yields infinity, an `atan2` defined at the origin, and range remapping. `import sk.math;`",
  "sk.blend":
    "CSS `mix-blend-mode` and Porter-Duff compositing on premultiplied colours, W3C formulas exactly: sixteen blend modes as types for `blend<M>`, fifteen operators for `composite<Op>`, and `Color` forms in sRGB-encoded or linear light. `import sk.blend;`",
  "sk.sdf":
    "2D signed distance fields in pixels, the convention of `input.sd`: exact shapes from circles to stars, unions, smooth unions and cut-outs, mirroring and repetition, and antialiased fills, strokes, feathers, glows and normals. `import sk.sdf;`",
  "sk.ease":
    "Easing as CSS defines it, `cubic-bezier()`, `steps()` and `linear()`, the Penner set, a closed-form spring, and envelopes for effects timed by `input.time` and pointer times. `import sk.ease;`",
  "sk.noise":
    "Procedural noise with documented ranges: integer PCG hashes identical on every GPU, Perlin, simplex and value noise in 2D and 3D with analytic derivatives, Worley cells, fractals (`fbm`, turbulence, ridged, domain warp, curl) over any noise type, and dither patterns. `import sk.noise;`",
  "sk.sample":
    "Kernels over the engine's samplers: Gaussian, box, disc, directional and radial blurs, chromatic aberration and dispersion, displacement, bicubic resampling, sharpening and mosaics, each with the reach to declare in `[SkBackdropReach]`. `import sk.sample;`",
  "sk.light":
    "Light for flat UI: normals from distances, bevels, height fields and normal maps; Fresnel and Snell refraction as a pixel offset; diffuse, Blinn-Phong, GGX, rim and anisotropic highlights; shadows that match CSS `box-shadow`; the Henyey-Greenstein phase function for light scattered in fog and haze. `import sk.light;`",
  "sk.tone":
    "Light above SDR white: Reinhard, extended Reinhard, filmic and ACES-fitted tone curves per channel or by luminance, the colour display transforms ACES RRT + ODT, AgX and Khronos PBR Neutral, a soft-knee bloom threshold and luminance compression, exposure in stops, a soft clip that rolls highlights into the headroom left, nits conversions, and PQ and HLG. Pairs with `[SkBackdropLinear]`. `import sk.tone;`",
  "sk.gpu":
    "The contract of a `window.gpu` shader imported from a `.slang` file: `[SkShader]` entry points, `[SkWorkgroup]`, the field hints `[SkDefault]`, `[SkRange]` and `[SkColor]` that become the defaults of `writer()`, and the two pass interfaces. A struct that implements `IFullscreenPass` (`float4 shade(PassInput input)`) or `IComputeKernel` (`void run(uint3 id)`) is the whole shader: its fields are bind group 0, named after the struct (a struct without fields takes no group), and the build writes its entry points, which `loadShader` hands back as `vertex` and `fragment`, or `compute` with `dispatchSize(width, height, depth)`. `import sk.gpu;`",
  "sk.gpu.fullscreen":
    "The vertex half of a fullscreen pass written by hand: one triangle over the whole target from three vertices and no vertex buffer, with a 0..1 `uv` whose origin is the top-left corner. For a pass with several fragment entry points or targets; `IFullscreenPass` uses it for you. `import sk.gpu.fullscreen;`",
  "sk.gpu.sample":
    "Filter kernels over a texture and sampler (`TextureSource`, or any `ISampler`), for `window.gpu` passes: blur pyramids (13-read and Karis downsamples, tent and smooth upsamples, the dual filter), Sobel edges and the Kuwahara filter. It brings the kernels documented under `sk.sample` with it (Gaussian, box, disc, directional and radial blurs, chromatic aberration, dispersion, displacement, bicubic resampling, sharpening and mosaics): both modules re-export them from `sk.filter`. Points are in the source's pixels. `import sk.gpu.sample;`",
  "sk.gpu.pack":
    "Values in fewer bits for G-buffers and storage buffers: octahedral unit normals, depth back to view distance for normal, reversed and infinite projections, a float's bits in an `rgba8unorm` texel, RGBA8 in a `uint`, and HDR colour in the `rgb9e5ufloat` layout. `import sk.gpu.pack;`",
  "sk.gpu.grid":
    "Compute dispatch arithmetic: a cell's index in a row-major grid and back, in 2D and 3D, whether a cell lies inside (the guard for workgroups that overhang the grid), the cell's centre in 0..1, and neighbours wrapped round a ring or torus or held at the edge. `import sk.gpu.grid;`",
};

export const guides: readonly Guide[] = [
  ...sk,
  ...color,
  ...math,
  ...blend,
  ...sdf,
  ...ease,
  ...noise,
  ...sample,
  ...light,
  ...tone,
];
