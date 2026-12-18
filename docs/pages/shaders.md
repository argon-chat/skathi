---
title: Shader library
label: Shader library
description: "Public Slang modules for writing Skathi shaders and the signatures of built-in CSS effects."
section: Reference
order: 6.5
---

# Shader library

An app's `--shading` effects are written in [Slang](https://shader-slang.org/) under `shaders/`.
They import Skathi's shader modules by name; `sk build`, `sk dev` and `sk check` provide them, so
there is nothing to install or copy into the app.

```slang
import sk;       // EffectInput and IEffect
import sk.color; // Color and colour-space conversions
```

The [shader library guide](/guides/shader-library/) walks through writing an effect with them.

To adjust a whole window after Skathi has drawn it, define [`finalColor`](/guides/final-color/)
in `shaders/render.slang`. The app can [set four vectors per window](/window-api/set-final-color-params/).

Shaders for `window.gpu` that an app imports from `.slang` files use the same modules apart from
`sk` and `sk.sample`, which read the inputs of a CSS effect: they import `sk.gpu` in place of `sk`,
and `sk.gpu.sample` for the kernels over a texture. A pass or compute kernel can be a single struct
that implements `IFullscreenPass` or `IComputeKernel`. The [GPU shaders guide](/guides/gpu-shaders/)
walks through writing one, its bind groups and vertex buffers, and how it ships.

| Module                                    | What it gives                                                                                                 |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| [`sk`](#sk)                               | Effect attributes, `IEffect`, pixel coordinates and backdrop sampling through `EffectInput`, and `SkTexture`. |
| [`sk.color`](#skcolor)                    | Colour-space conversions, mixing, contrast, colour differences, harmonies, spectra, kelvin and white balance. |
| [`sk.math`](#skmath)                      | `SK_PI`, `SK_TAU`, `floorMod`, `safeDiv`, `safeAtan2` and `remap`.                                            |
| [`sk.blend`](#skblend)                    | CSS blend modes with `blend<M>` and Porter-Duff compositing with `composite<Op>`.                             |
| [`sk.sdf`](#sksdf)                        | Distance fields for shapes, smooth unions, repetition, strokes and glows.                                     |
| [`sk.ease`](#skease)                      | CSS easing curves, stepped timing, springs and time envelopes.                                                |
| [`sk.noise`](#sknoise)                    | Hashes, Perlin, simplex and Worley noise, fractals, curl and dithering.                                       |
| [`sk.sample`](#sksample)                  | Blur kernels, dispersion, displacement, bicubic sampling and sharpening.                                      |
| [`sk.filter`](#sksample)                  | `ISampler` and the kernels themselves, which `sk.sample` and `sk.gpu.sample` re-export.                       |
| [`sk.light`](#sklight)                    | Normals, bevels, refraction, highlights, shadows and scattering.                                              |
| [`sk.tone`](#sktone)                      | Tone curves, ACES, AgX and PBR Neutral, bloom thresholds, exposure, soft clipping, nits and PQ/HLG encoding.  |
| [`sk.gpu`](#skgpu)                        | `window.gpu` shaders: `[SkShader]`, `[SkWorkgroup]`, field hints, `IFullscreenPass` and `IComputeKernel`.     |
| [`sk.gpu.fullscreen`](#skgpufullscreen)   | The fullscreen-triangle vertex stage.                                                                         |
| [`sk.gpu.sample`](#skgpusample)           | Blur pyramids, edges, Kuwahara and the `sk.sample` kernels over a texture and sampler.                        |
| [`sk.gpu.pack`](#skgpupack)               | Octahedral normals, linear depth, floats in RGBA8, RGBA8 and RGB9E5 in a `uint`.                              |
| [`sk.gpu.grid`](#skgpugrid)               | Grid indices and cells for compute dispatches, bounds, wrapping and clamping.                                 |
| [Built-in CSS effects](#built-in-effects) | Effect arguments, ranges and defaults for `--shading`.                                                        |

## Conventions

- **Colour encodings.** An `[SkColor]` parameter is straight-alpha, sRGB-encoded RGBA. Samples of
  the backdrop, the content and colour images are premultiplied and sRGB-encoded. `shade` returns
  premultiplied, sRGB-encoded RGBA unless the effect opts into straight alpha. `Color` names each of
  these in its constructors, so a conversion is never implicit. A `[SkBackdropLinear]` effect reads
  its backdrop and returns its result in premultiplied linear light instead, 1.0 at SDR white.
- **Units.** Lengths and `input.px` are device pixels; `input.local` runs 0..1 across the element.
  Hues are degrees.
- **Cost.** Modules are compiled into each effect that imports them, and only what the effect calls
  reaches its shader. A module costs a little compile time when imported, nothing at run time when
  unused.
- **Backends.** Every function gives the same result on DirectX 12, Metal and wgpu (Vulkan and
  DirectX 12), which the test suite checks case by case on each of them.
