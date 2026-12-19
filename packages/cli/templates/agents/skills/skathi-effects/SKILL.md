---
name: skathi-effects
description: Add or change a visual effect on an element of a Skathi app that CSS has no property for — frosted or liquid glass, grain, glow, ripples at the press point, animated gradients, distortion of what is behind or inside an element. Effects are Slang shaders in shaders/ applied with the --shading CSS property. Use when asked for such an effect, when editing a shaders/*.slang file, or when a --shading declaration does not draw.
---

# Shader effects for CSS

An effect is a Slang struct in the app's `shaders/` folder, applied to an element from CSS:

```css
.toolbar {
  --shading: tinted-glass(#3d7fff, 0.35, 14px);
}
```

This is Skathi's own system. It is not GLSL, not WGSL and not a WebGL canvas, and there is no
`uniform`, `gl_FragCoord` or `main()`. Write from the rules below and the reference, not from memory
of other shader systems.

## 1. Is a shader needed

- `backdrop-filter: blur()`, `box-shadow`, `mask` and gradients are CSS and cost less. Use them when
  they give the look.
- Three effects are built in and need no file:

| Effect                                                      | What it draws                                  |
| ----------------------------------------------------------- | ---------------------------------------------- |
| `frost(<number:strength>, <length:radius>?, <color:tint>?)` | blurred backdrop, crystalline grain, rim light |
| `noise(<number:amount>, <length:scale>?, <number:speed>?)`  | film grain over the element                    |
| `glow(<color>?, <length:radius>, <number:strength>)`        | a soft halo around the element's rounded edge  |

- Look in `shaders/` for an effect the app already has before adding one.

## 2. Write the effect

`shaders/<name>.slang`, one `[SkEffect]` struct per file. The fields are the CSS arguments, in order.

```slang
import sk;
import sk.color;

[SkEffect("tinted-glass")]
struct TintedGlass : IEffect
{
    [SkColor] [SkDefault("#3d7fff")] float4 tint;
    [SkDefault("0.35")] [SkRange(0.0, 1.0)] float amount;
    [SkLength] [SkBackdropRadius] [SkDefault("12")] float blur;

    float4 shade(EffectInput input)
    {
        Color back = Color.fromPremultiplied(input.backdrop);
        Color glass = back.mix<Oklch>(Color.fromSrgb(tint), amount);
        return glass.withAlpha(1.0).toPremultiplied();
    }
};
```

A `.slang` file in `shaders/` without an `[SkEffect]` struct is a module: `shaders/waves.slang` is
`import waves;` from an effect beside it.

### Parameters

| Attribute                        | On                    | Meaning                                                                    |
| -------------------------------- | --------------------- | -------------------------------------------------------------------------- |
| `[SkColor]`                      | `float4`              | A CSS `<color>`, straight alpha, sRGB-encoded                              |
| `[SkLength]`                     | `float`               | A CSS `<length>`, in device pixels like `input.px`                         |
| `[SkDefault("…")]`               | any field             | The value when the argument is left out; a hex colour, a number, a case name |
| `[SkRange(a, b)]`                | `float`               | The argument is clamped to it                                              |
| `[SkOptional]`                   | a field               | May be left out; must differ in CSS type from the next parameter           |
| `SkColors<N>`                    | a field type          | A list of up to `N` colours in one argument, separated by spaces           |
| `SkTexture`                      | a field type          | An image, `url(...)` in CSS; `[SkLinear]` for data such as a normal map    |
| an `enum`                        | a field type          | Chosen by name in CSS: `SoftDots` is `soft-dots`                           |

Filled by the host, not CSS arguments:

| Attribute                 | Field    | Holds                                                                        |
| ------------------------- | -------- | ---------------------------------------------------------------------------- |
| `[SkPointer]`             | `float2` | The pointer, in `input.local` units                                          |
| `[SkPress]`               | `float4` | Latest press: position `.xy`, time `.z`, held `.w`                           |
| `[SkRelease]`             | `float3` | Latest release: position `.xy`, time `.z`                                    |
| `[SkPointerTimes]`        | `float3` | When the pointer last moved, entered and left the window                     |
| `[SkQuality]`             | `float`  | 0 full, 1 reduced, 2 minimal: the tier the machine can afford right now      |

### What `shade` reads

- `input.local`: 0..1 across the element. `input.px`: the element's device pixels.
  `input.centered()`: the centre at (0,0), the shorter axis spanning -1..1, so a pattern does not
  stretch with the element. `input.time`: seconds on the effect's clock.
- `input.backdrop` and `input.backdropAtPx(px)`: what is behind the element, here and at another
  point. Needs `[SkBackdrop]` on the struct, or a `[SkBackdropRadius]` or `[SkBackdropReach]` field.
- `input.content` and `input.contentAtPx(px)`: the element's own painting. Needs `[SkContent]`.
- `input.historyAtPx(px)`: the effect's own state from the last frame. Needs `[SkHistory]`.

The `…AtPx` forms take a point in `input.px` space, so an offset is `input.px + offset`. The forms
without `Px` (`backdropAt`, `contentAt`, `historyAt`) take a window UV, `input.uv`, not `input.local`.

A sample the effect did not ask for reads zero, with no error.

## 3. Rules that are easy to get wrong

- **Colour encoding.** `shade` returns premultiplied, sRGB-encoded RGBA. Go through `Color` from
  `sk.color` so no conversion is implicit: `Color.fromSrgb(field)` for an `[SkColor]`,
  `Color.fromPremultiplied(sample)` for a backdrop or content sample, `.toPremultiplied()` to return.
  `sk_premultiply(field)` returns an `[SkColor]` as is.
- **Animation.** An effect repaints only when asked. Put `[SkAnimated]` on the speed that multiplies
  `input.time`; at 0 the effect is still. For motion that follows a press, mark the field
  `[SkAnimatedFor(seconds)]`. Without either, `input.time` does not advance on screen.
- **Backdrop cost.** A `[SkBackdrop]` effect copies the whole window each frame, and blurs the whole
  window with `[SkBackdropRadius]`. Put `[SkBackdropReach]` on the length that bounds how far outside
  the element the effect reads, so only that area is copied.
- **Drawing outside the box.** Mark one length `[SkBleed]`; `input.local` then runs outside 0..1 there.
- **Rotation.** A `[SkContent]` effect cannot draw a rotated or skewed element; it shows unshaded.
- **One effect per element.** A second function in `--shading` is dropped.
- **Limits.** 32 floats of parameters per effect, at most four `SkTexture` fields, at most one each of
  `[SkAnimated]`, `[SkBleed]`, `[SkBackdropRadius]` and `[SkBackdropReach]`.

## 4. The library

`import` by name; only what the effect calls reaches the compiled shader.

| Module      | For                                                                         |
| ----------- | --------------------------------------------------------------------------- |
| `sk.color`  | `Color`, colour spaces, `mix<Oklch>`, `lighten`, `contrast`, ramps          |
| `sk.math`   | `SK_PI`, `SK_TAU`, `remap`, `safeDiv`                                       |
| `sk.blend`  | CSS blend modes, Porter-Duff compositing                                    |
| `sk.sdf`    | Distance fields: shapes, smooth unions, strokes, glows                      |
| `sk.ease`   | CSS easings, springs, time envelopes                                        |
| `sk.noise`  | Hashes, Perlin, simplex, Worley, fractals, dithering                        |
| `sk.sample` | Blur kernels, dispersion, displacement, sharpening over the backdrop        |
| `sk.light`  | Normals, bevels, refraction, highlights, shadows                            |
| `sk.tone`   | Tone curves and HDR light                                                   |

Read the module's section in https://skathi.land/shaders.md for a function's signature before
calling it. https://skathi.land/guides/shader-library.md has a worked effect for each module: a
ripple at the press point, a frosted panel with a dispersive rim, a glass button, film grain.

## 5. Use it from CSS

```css
.call-card {
  --shading: glow(#7fd4ff, 10px, 0.35);
  transition: --shading 420ms ease;
}
.call-card.hot {
  --shading: glow(#ff2d95, 34px, 1);
}
```

- Arguments are separated by commas; the colours of one `SkColors` argument by spaces.
- Numbers, lengths and colours of the same effect interpolate; an enum switches halfway; two
  different effects cross-fade. Declare the `transition` on the base rule, not on the state rule.
- `var()` works in arguments. A missing variable without a fallback cancels the effect.

Turn the effect off where the machine is short of power, and give an effect with levels of detail a
`[SkQuality]` field to branch on:

```css
@media (currently-power-scheme: saving), (currently-compute-pressure: serious) {
  .glass {
    --shading: none;
    background-color: #262634;
  }
}
```

## 6. Check it

1. Run the project's `check` script: `sk check` compiles every effect and reports a wrong attribute,
   a type error or an argument that does not match the signature, by file and line. `sk dev`
   recompiles an edited `.slang` file and reloads it in the running app.
2. Look at it in the running app, as in the `skathi-verify` skill:

```sh
bunx sk ctl effects                                   # effects and the elements using them
bunx sk ctl effects set --node N --value 'glow(#ff2d95, 34px, 1)'   # try a value live
bunx sk ctl effects reset --node N
bunx sk ctl logs                                      # a dropped effect prints why
bunx sk ctl screenshot shot.png
```

3. For an effect with `[SkQuality]`, look at each tier:
   `bunx sk ctl power --scheme saving --pressure fair`, then `--scheme system --pressure system`.

## Reference

- https://skathi.land/shaders.md: every module, attribute and built-in effect.
- https://skathi.land/guides/shader-library.md: writing effects with the library.
- https://skathi.land/guides/adaptive-effects.md: the quality slot and the power media features.
- https://skathi.land/devtools/effects.md: trying a --shading value under Application > Effects.

A shader for `window.gpu` (a render or compute pipeline of your own, imported from TypeScript) is a
different thing with different modules: https://skathi.land/guides/gpu-shaders.md.
