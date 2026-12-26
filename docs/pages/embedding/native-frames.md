---
title: "Native frames: <sk-surface>"
label: Native frames
description: Show what a native renderer draws (a video player such as libmpv, a game engine, another process) inside a Skathi element, with Vue or Svelte UI over and around it. The element, its events, and presenting frames from Rust.
section: Embedding
order: 4
since: "0.4"
---

This is the part a webview cannot do. Some content is drawn by native code: a video player built on libmpv, a game engine's viewport, a renderer in another process. [`<sk-surface>`](/web-platform/sk-surface/) shows it inside the page as an ordinary box: `object-fit`, `border-radius`, `overflow` clipping, transforms, opacity and z-order apply, and the app's controls sit over it like over any other element. No second window glued on top, no airspace problems.

The program that embeds Skathi presents frames to a surface by name, and every `<sk-surface>` with that `name` shows the newest one.

On Windows a frame can be a Direct3D 11 or 12 texture, or one shared from another device, process or Vulkan; on macOS a Metal texture, an IOSurface or a CVPixelBuffer. Either way it never leaves the GPU. On Linux the element and the API exist, and frames are CPU BGRA.

## The element

```vue
<template>
  <div class="player">
    <sk-surface name="player" class="video" @surfaceresize="resized" @surfacelost="lost" />
    <PlayerControls class="overlay" />
  </div>
</template>

<style scoped>
.player {
  position: relative;
}
.video {
  width: 100%;
  aspect-ratio: 16 / 9;
  border-radius: 12px;
  background: #000;
}
.overlay {
  position: absolute;
  inset: auto 0 0 0;
}
</style>
```

| Event                  | When                                                                                                                            | Carries                                                                                                             |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `surfaceresize`        | the painted content box changes, and on first layout                                                                            | `width`, `height` (physical px), `devicePixelRatio`                                                                 |
| `surfaceready`         | the first frame shows                                                                                                           | `width`, `height` of that frame                                                                                     |
| `surfacelost`          | the frame goes                                                                                                                  | `reason`: `"cleared"` or `"device"`                                                                                 |
| `surfacedisplaychange` | the [display](#the-display) is first known, changes, the window switches to or from HDR output, or the element moves to another | `headroom`, `potentialHeadroom`, `refreshRate`, `sdrWhiteNits`, `hdr`, `hdrCapable`, `outputHdr`, `variableRefresh` |

The box is 300 × 150 unless CSS sizes it, and `object-fit` defaults to `contain`, as on `<video>`. Until the first frame it paints nothing, so a background or a placeholder under it shows. Several elements may name the same surface; each shows the same frame at its own size.

## The producer

The Rust side is a `SurfaceHandle`: `skathi::surface(name)` from anywhere, or `HostContext::surface` in `setup`. It is `Send + Sync` and cheap to clone; present from the thread that renders.

```rust
let surface = skathi::surface("player");

let info = surface.info();        // width × height in physical px, scale, visible, display
let stats = surface.stats();      // frames presented, frames shown
let _watch = surface.on_change(|surface, event| match event {
    skathi::SurfaceEvent::Changed(info) => resize_render_target(info.width, info.height),
    skathi::SurfaceEvent::DisplayChanged(_) => retarget(&surface.info()),
    skathi::SurfaceEvent::DeviceLost => release_gpu_resources(),
    skathi::SurfaceEvent::DeviceReady => recreate_gpu_resources(),
});
```

`info().width` and `height` are the largest element's content box in physical pixels, 0 while no element shows the surface. Render at that size and the picture is 1:1 with the screen. `on_change` keeps reporting until the `SurfaceWatch` it returns is dropped.

### CPU frames, every platform

The simplest path, and the one to start with: BGRA pixels in memory.

```rust
use std::time::Duration;

let surface = skathi::surface("preview");
std::thread::spawn(move || {
    let mut pixels = Vec::new();
    let mut t = 0u32;
    loop {
        std::thread::sleep(Duration::from_millis(16));
        let info = surface.info();
        if !info.visible || info.width == 0 {
            continue; // nothing on screen shows it: render nothing
        }
        let (w, h) = (info.width, info.height);
        pixels.resize((w * h * 4) as usize, 0);
        for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            px.copy_from_slice(&[(x + t) as u8, (y + t) as u8, 160, 255]); // B, G, R, A
        }
        surface.present_bgra(&pixels, w, h, (w * 4) as usize).ok();
        t += 2;
    }
});
```

| Call                                 | Frame                                                 |
| ------------------------------------ | ----------------------------------------------------- |
| `present_bgra(pixels, w, h, stride)` | BGRA, straight alpha                                  |
| `present_bgrx(pixels, w, h, stride)` | BGRX: the fourth byte is ignored, the frame is opaque |
| `clear()`                            | none: the element paints nothing, `surfacelost` fires |

`stride` is the length of one row in bytes, so a frame cut out of a bigger buffer needs no copy. A CPU frame is uploaded to the GPU once per frame shown; at 4K and 60 fps that is about 2 GB/s, which is when the GPU paths below pay off.

### What a present costs the UI

Nothing waits for the UI. A present stores the frame and returns; the element takes the newest one on its next paint, and only while it is visible: a frame presented under `display: none`, outside a scroll clip or in a hidden window costs no upload. A producer that presents faster than the screen refreshes only loses frames, never time: while the newest GPU frame is still being copied, the element shows the newest frame whose copy has finished, so a producer at or above the refresh rate drops frames instead of freezing. `stats().shown` against `stats().presented` tells how many reach the screen; [`on_frame`](#knowing-when-a-frame-is-on-screen) tells which, and when.

Many small surfaces are fine too, such as material previews or live thumbnails. On Windows, the D3D12 and shared wgpu frames that are ready for one UI frame go to the window in a single GPU submit; a frame that is not ready waits for the next one without holding up the others. In our test on an RTX 5070, going from 1 to 32 surfaces of 256 × 256 at 60 fps added about 0.3 ms of UI-thread time per frame. There is no fixed limit on their number. D3D11 and CPU frames are still one upload each, and so is the 8-bit conversion of a half-float frame in an SDR window, so prefer D3D12 or wgpu and `Bgra8` for a whole wall of them.

A surface can also be the picture of an `<sk-layer>` ([What backdrops see](/embedding/native-layer/#what-backdrops-see)). The backdrops over the layer then count as one more place it is shown: `info().visible` is true while an element showing it can be on screen or one of those backdrops read it in the frame last drawn, and the layer's box competes with the elements' for `info()`'s size.

## GPU frames, Windows and macOS

On Windows and macOS the frame can stay on the GPU. Pick the path by what the producer renders with:

| Producer                                                         | Path                                                       |
| ---------------------------------------------------------------- | ---------------------------------------------------------- |
| wgpu on Windows, using Skathi's device                           | [`WgpuContext` and `WgpuTarget`](#shared-wgpu-on-windows)  |
| wgpu on Windows, with features or limits of its own              | [`WgpuContext::request_own`](#a-wgpu-device-of-your-own)   |
| D3D11, can use Skathi's device                                   | `present_d3d11_texture` on `d3d11_device()`                |
| D3D12, can use Skathi's device                                   | `present_d3d12` on `d3d12_device()`, with a fence          |
| D3D11 or D3D12 on its own device, or in another process          | `SharedTexture` with a keyed mutex or a fence              |
| Vulkan on Windows                                                | a D3D12 shared texture and fence, imported into Vulkan     |
| Metal, can use Skathi's device                                   | `present_metal_texture` on `metal_device()`, with an event |
| Metal on another device, another process, anything on IOSurfaces | `SharedTexture::from_iosurface` or `from_mach_port`        |
| VideoToolbox, AVFoundation, ScreenCaptureKit                     | `present_cv_pixel_buffer`                                  |
| CPU, or anything else                                            | `present_bgra`, `present_bgrx`                             |

[GPU frames on Windows](/embedding/gpu-frames/) and [GPU frames on macOS](/embedding/gpu-frames-macos/) cover the platform APIs. Those paths copy the frame into a texture the surface owns, so the producer gets its texture back as soon as that copy has run. The shared wgpu path below lets the window copy straight from your target.

Metal and D3D12 keep up to five copy slots during a burst and trim back to at most two in steady use. They retire slots of the previous size or format once the GPU and compositor release them. After `clear()`, the surface releases all its copy slots once it has stayed clear for 50 ms (three refreshes at 60 Hz) and any outstanding copies and reads have finished. A GPU present during that grace period can reuse the slots.

On macOS, `footprint -v` lists the window's presentation buffers as `CAMetalLayer Display Drawable`. Core Animation can supply more distinct IOSurfaces over a window's lifetime than the layer's `maximumDrawableCount`. On a macOS 26.7.2 virtual 60 Hz display, one unchanged BGRA8 layer had three resident drawables with `nextDrawable`, four with `CAMetalDisplayLink`, and four or five when alternating the two paths. The display link still supplied four with the maximum set to two or preferred latency set to one. On an Apple Silicon Mac mini with macOS 26.4, a 1600 × 1000 window kept three with `nextDrawable` and four with the display link, idle and repainting, at a maximum of two as at three; buffers of a size the window had left stayed resident until new ones replaced them. An embedder's screen-sized player window on an M3 Max (3456 × 1994) kept five, 133 MiB, at a maximum of two as at three, playing, paused and at 1080p, with no change in frame pacing. The maximum caps drawables in flight, not this count. [`metal_frame_source`](/embedding/desktop/#the-frame-source-on-macos) keeps a window on one path; its measurements are on that page. Clearing a surface releases its copy slots independently of these window buffers.

### Shared wgpu on Windows

With the `webgpu` feature, Rust code can draw into a `<sk-surface>` on the same wgpu device and queue as Skathi's WebGPU clients. Use wgpu 31. The window copies the finished image into its atlas once, with no CPU readback or shared handles.

Request a `WgpuContext` on a worker after the first window has drawn. The first request creates the context if a canvas hasn't already done so. Keep it across frames. The context and targets can move between threads. Submit and present each target in order on one producer thread.

This draws one blue frame. The surface keeps it alive after the function returns.

```rust
use skathi::{SurfaceError, SurfaceHandle, WgpuContext};

fn blue(surface: &SurfaceHandle, gpu: &WgpuContext) -> Result<Option<u64>, SurfaceError> {
    let info = surface.info();
    if !info.visible || info.width == 0 || info.height == 0 {
        return Ok(None);
    }
    let mut target = gpu.create_target(info.width, info.height)?;
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target.acquire()?,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    gpu.queue().submit([encoder.finish()]);
    // SAFETY: the last use is a render pass on this queue and no aliases escape.
    unsafe { target.present(surface).map(Some) }
}
```

The default `create_target` takes straight-alpha, sRGB-encoded `Bgra8Unorm`. For [half-float frames](#half-float-frames), replace the target creation line above with

```rust
let mut target = gpu.create_target_with_format(info.width, info.height, skathi::SurfaceFormat::Rgba16Float)?;
surface.set_format(target.format());
```

Set the surface format once per format change. A mismatch returns `SurfaceError::FormatMismatch` and leaves the previous frame in place. Use a `wgpu::TextureFormat::Rgba16Float` render pipeline and write straight-alpha linear scRGB. A value of 1.0 is SDR white. Highlights can reach [`surface.info().content_headroom()`](#a-video-player).

Both formats take one GPU copy into the window atlas. HDR output uses the original half floats. With HDR output off, the first SDR draw of a half-float frame clamps RGB to 0…1 and encodes sRGB in a shader pass before that copy. SDR windows share the result.

For animation, call `WgpuContext::request()?` once and rotate two or three targets. If `acquire()` returns `Busy`, try the next target or skip this frame. `rendered()` only tells you the producer has finished. The surface can still hold the image for another paint or a pop-out window.

`present` is unsafe because you can keep a copy of the view or its texture. Leave the texture in render attachment state. Don't destroy it or use any alias until you acquire the target again. The returned ID matches [`on_frame`](#knowing-when-a-frame-is-on-screen). A hidden surface reports the frame as dropped and keeps the latest image for when it becomes visible. Call `clear()` to release that image.

Use the physical dimensions in `surface.info()`. Replace your targets when those change, including after a DPI change or a move to another window. Keep the same surface name. On `SurfaceEvent::DeviceLost`, `DeviceChanged` or `gpu.is_lost()`, drop the old targets, pipelines and context. Request the new generation on `SurfaceEvent::DeviceReady`; until then a request can return `NoDevice`.

Don't destroy the shared device or replace its callbacks. A device removal caused by your work resets the UI too. If you already render on a separate device or in another process, use [shared textures and fences](/embedding/gpu-frames/#with-a-fence) to keep that separation.

### A wgpu device of your own

The shared device has WebGPU's default limits and few features, which suits the page. A renderer that needs more asks for its own:

```rust
use skathi::{WgpuContext, WgpuRequestError, WgpuRequirements};
use wgpu::Features;

fn renderer_device() -> Result<WgpuContext, String> {
    let needs = WgpuRequirements {
        label: Some("viewport".into()),
        features: Features::TEXTURE_COMPRESSION_BC | Features::DEPTH_CLIP_CONTROL,
        optional_features: Features::TIMESTAMP_QUERY | Features::INDIRECT_FIRST_INSTANCE,
        limits: wgpu::Limits {
            max_storage_buffers_per_shader_stage: 16,
            max_sampled_textures_per_shader_stage: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    WgpuContext::request_own(&needs).map_err(|error| match error {
        // This GPU will never do. The window goes on without your renderer.
        WgpuRequestError::Unsupported(lacks) => format!("{lacks}"),
        // No device yet, or it is being replaced: ask again on `SurfaceEvent::DeviceReady`.
        other => format!("not now: {other}"),
    })
}
```

The rest works as above: `create_target`, `acquire`, `present`. It is a second wgpu device with its own queue on the window's Direct3D 12 device, so frames still reach the page with one GPU copy. WebGPU in the page keeps the shared device whatever you ask for. Neither side sees the other's validation errors, and destroying your wgpu device leaves the page's alone.

- **What you got**: `features()` and `limits()`. Limits are granted as asked, never higher.
- **What is missing**: `WgpuShortfall` has the adapter with its driver, every missing feature, and each limit with the wanted and the available value, all at once. Its `Display` is one line you can show the user.
- **Experimental features** such as ray queries need wgpu's token in `experimental_features`. Without it a required one is reported in `features_without_consent`, and an optional one is left out.
- **Errors**: set `device().on_uncaptured_error(...)`. wgpu's default panics. Leave the device lost callback alone, `is_lost()` uses it.
- **Device loss**: as with the shared context, drop everything and call `request_own` again with the same requirements. A GPU hang caused by your work still resets the whole window.

Ask on a worker thread and keep the context: every call makes a new device. In a debug build on an RTX 5070, the first wgpu device of the process took about 0.7 s, most of it wgpu looking at every GPU of the machine, and the next one 0.1 s. Each took 46 MB of video memory with the default `MemoryUsage` hint and 226 MB with `Performance`, which reserves larger blocks for a renderer that allocates a lot.

To choose the GPU, or to turn on the debug layer or a capture tool, see [GPU setup](/embedding/gpu-setup/).

## Half-float frames

A surface takes 8-bit BGRA unless it is told otherwise. A producer that renders in linear light, such as a video player tone-mapping HDR video or a renderer with an FP16 framebuffer, can hand over half floats instead. Set the surface's format once, from native code, before presenting:

```rust
use skathi::SurfaceFormat;

let surface = skathi::surface("player");
surface.set_format(SurfaceFormat::Rgba16Float);
```

From then on the surface takes half-float RGBA and refuses 8-bit frames, and the other way round for a `Bgra8` surface: a present of the wrong kind returns `SurfaceError::FormatMismatch` and shows nothing. Every path that makes sense takes them:

| Path                         | Half-float frame                                                                        |
| ---------------------------- | --------------------------------------------------------------------------------------- |
| CPU                          | `present_rgba16f(halves, w, h, stride)`: `&[u16]` of IEEE half bits, `stride` in values |
| Shared wgpu on Windows       | `create_target_with_format(w, h, SurfaceFormat::Rgba16Float)`                           |
| D3D11, D3D12, shared, Vulkan | `R16G16B16A16_FLOAT` (or `_TYPELESS`) textures, resources and shared handles            |
| Metal, IOSurface             | `RGBA16Float` textures; IOSurfaces with pixel format `'RGhA'`                           |
| CVPixelBuffer                | `kCVPixelFormatType_64RGBAHalf` (`'RGhA'`)                                              |

The values are linear extended sRGB: sRGB (BT.709) primaries, no transfer curve, 1.0 is SDR white, and values may go below 0 and above 1. That is what CoreVideo's `'RGhA'` holds in `kCGColorSpaceExtendedLinearSRGB`, and Windows' scRGB. Alpha is straight, as in the 8-bit paths.

### What shows

On a standard window every frame is mapped into the window's 8-bit sRGB: each channel is clamped to 0…1 and then encoded with the exact sRGB curve, the one gradients and video already go through. Values from 0 to 1 are never touched; there is no tone-curve shoulder below 1.0, and anything brighter than SDR white is clipped to it. Two things follow:

- **SDR content looks exactly as on the 8-bit path.** Linearise your 8-bit sRGB frames with the sRGB EOTF and they look identical to the BGRA8 path: Skathi's tests put all 256 sRGB code values through half floats and get every one back unchanged, on Direct3D 11, Direct3D 12 and Metal.
- **Highlights clip.** A producer that has highlights above 1.0 and wants them rolled off rather than clipped tone-maps them itself, to the element's [`content_headroom()`](#a-video-player).

GPU frames stay half float in the surface's own textures. An SDR window maps a frame into an 8-bit texture on its first draw. An HDR window copies the half-float frame into its HDR atlas tile. On Windows D3D12, the slot allocates an 8-bit texture only on its first SDR read and keeps it until the slot retires. CPU frames are mapped when presented, on the producer's thread, through a table. A half-float frame takes twice the memory of an 8-bit one. Each GPU frame shown in SDR needs one conversion pass.

### HDR windows

On Windows (Direct3D 12 and Direct3D 11) and macOS, a window whose display is in HDR draws HDR while it shows a half-float surface that may be brighter than SDR white: a visible element whose [`dynamic-range-limit`](/css/dynamic-range-limit/) allows more than 1.0 on that display (on macOS, at the screen's `potential_headroom`). The element then shows the frame's own values, clamped to that limit and to the display's headroom, instead of the 8-bit mapping. Two seconds after no such element is visible, the window goes back to standard output.

- **Windows** switches the swap chain to `R16G16B16A16_FLOAT` in scRGB (`DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`).
- **macOS** switches the window's layer to `RGBA16Float`, tagged extended sRGB (extended Display P3 for a window that asked for Display P3), and asks for EDR. Going back restores the colour space the layer had. The tag is what the layer holds; before, it was the screen's own colour space, which over-saturated colours on a P3 panel, and the layer stayed untagged after it left EDR.

Everything else in the window looks as it did. The page is still blended in sRGB-encoded values, as on an 8-bit target, now into a half-float one. On Windows a last pass makes it linear, with 1.0 at the SDR white Windows composes SDR content at (`sdr_white_nits / 80` in scRGB); on macOS the layer takes the encoded values as they are, extended sRGB being sRGB's curve continued past 1.0, and EDR's 1.0 already is SDR white. Skathi's renderer tests draw text, translucent fills, antialiased corners and half-float tiles both ways on Direct3D 11, Direct3D 12, wgpu and Metal: every pixel of the HDR page is within one 8-bit code value of the standard one, and the output at SDR white encodes back to it within one code value. A tile of 4.0 limited to 2.5 shows at 2.5 times SDR white, and under `standard` at SDR white.

An HDR window preserves negative channels from half-float surfaces. These encode colors outside BT.709 and follow the sign-preserving extended sRGB curve. Tint, grayscale, and translucent elements over the surface operate on the signed, encoded values.

SVG color matrices clamp their output to 0…1. Backdrop blur and `--shading: frost()` clamp the filtered backdrop to the SDR range. `glow()` and `noise()` composite their own colors over the surface. CSS `brightness()` and `grayscale()` keep light above SDR white, up to the element's `dynamic-range-limit`. The supported forms of CSS `blur()` and `drop-shadow()` draw box effects without sampling surface pixels.

A switch recreates the swap chain or reconfigures the layer, once each way; on macOS a new headroom tag only retags the layer. On macOS 14 and later the frame that switches was handed a drawable of the old format; it is drawn in that format, so neither side of a switch shows a black or garbled frame. In HDR a window keeps a half-float copy of the page, and its swap chain is half float too, so it takes about three times the memory of an 8-bit one. At 3840×2160 with 96 full-window translucent layers, a Direct3D 12 frame took 23.4 ms in HDR against 23.2 ms standard on an RTX 5070.

On an SDR display, with HDR off, on Linux, and while no element needs it, a window draws exactly as before. The wgpu renderer can switch where its surface offers extended linear sRGB, but Linux windows stay SDR.

### Asking for HDR without a surface

A window can be asked to draw HDR whatever the page shows, for HDR content that is not a surface: a native layer under the page, for one. The request counts as a visible half-float element under `no-limit`: the window switches on a display in HDR, stays 8-bit on any other, and goes back two seconds after the request is withdrawn and no element needs HDR.

```rust
ui.request_hdr_output(true); // the main window; `request_hdr_output_for(id, true)` for another
```

The page asks with [`appWindow.hdrOutput`](/window-api/hdr-output/), and [`window.hdrOutput`](/window-api/config-window-hdr-output/) in `sk.config.json` starts the main window that way. All three set the same request for the main window, so the last one wins. The window then pays the [cost of an HDR window](#hdr-windows) for as long as it is asked, so withdraw it when the HDR content goes.

### Whether a window draws HDR

[`output_headroom`](#the-display) and the `(dynamic-range: high)` media query say whether a window can show HDR; [`output_hdr`](#the-display) says whether it does now. A switch either way fires `SurfaceEvent::DisplayChanged` and `surfacedisplaychange` (`outputHdr`), and `SK_LOG=info` logs it. A player that sets `dynamic-range-limit: standard` on SDR content to keep the window out of HDR sees `output_hdr` turn false two seconds later.

When HDR output turns off, the 8-bit path clips negative channels to zero. A producer can use `outputHdr` to switch to an SDR gamut mapping.

On macOS a screen's `headroom` stays 1.0 until some window on it asks for EDR, so a window decides by the screen's `potential_headroom` instead: it asks for EDR as soon as a visible half-float element's `dynamic-range-limit` allows more than 1.0 there, whatever else the screen shows. The same holds after a pause: when nothing has shown EDR for a while the system lets the headroom fall back to 1.0, and an element that needs HDR again, such as one whose limit goes back to `no-limit`, brings the window back into EDR. `output_headroom` is the current `headroom` and follows it as the system raises it, from 1.0 at the switch. The element is painted with the headroom read on each frame, so highlights already in the frame brighten with the system's ramp, not in the steps it is reported in.

### How far macOS raises the headroom

macOS raises a screen's headroom above 1.0 only while a window on it asks for EDR, and decides how far. On macOS 26 and later the window sets its layer's `preferredDynamicRange` to high and tags the layer's `contentsHeadroom` with the most that any such element's `dynamic-range-limit` allows at the screen's `potential_headroom`: 2.0 under `constrained`, the screen's maximum under `no-limit`, and in between for a `dynamic-range-limit-mix()`. The system then raises the headroom no further than that tag, so a window that only needs 2.0 does not push the screen to its maximum. The tag follows the elements while the window stays in HDR, and when the window goes back to standard output it sets the layer to standard range and clears the tag. Before macOS 26 the window sets `wantsExtendedDynamicRangeContent` instead, and the system may then raise the headroom up to the screen's maximum whatever the limit is. The element is still clamped to its limit. Which of the two the window uses is decided when the app runs, so one build covers both.

## Colour, alpha and white

What a compositor needs to know to match the page exactly:

|                | `Bgra8` frames                            | `Rgba16Float` frames                                      |
| -------------- | ----------------------------------------- | --------------------------------------------------------- |
| Primaries      | sRGB (BT.709), D65                        | the same; negative values reach colours outside it in HDR |
| Transfer curve | sRGB-encoded                              | none, linear light                                        |
| 1.0 means      | SDR white (code value 255)                | SDR white; more is brighter                               |
| Alpha          | straight: don't multiply the colour by it | straight                                                  |

- **An `_SRGB` texture format changes nothing here.** Skathi reads its bytes as they are stored, already encoded.
- **The page blends encoded values**, not light, as browsers do: `out = frame × alpha + page × (1 − alpha)` on sRGB-encoded colours, with the element's `opacity` multiplied into `alpha`. A half-float frame is encoded first, and an HDR window blends the same way with the sRGB curve continued above 1.0. So a half-transparent frame looks a little different from the same blend done in linear light. To get your own blend, do it in your renderer and present an opaque frame.
- **White in the page is SDR white, never the screen's peak.** On an SDR window, `#ffffff` and a frame's 1.0 are both code value 255. On an HDR window they both land at the SDR white level: `sdr_white_nits` on Windows, which the user picks with the "SDR content brightness" slider, and EDR's 1.0 on macOS. This is the reference, or paper, white to put your own UI at.

Skathi doesn't know your scene's exposure or working colour space. Apply exposure, tone mapping and the conversion to BT.709 before you present. A renderer that works in nits divides by `sdr_white_nits` to get surface values:

```rust
let white = info.display.sdr_white_nits.unwrap_or(80.0); // SDR: 1.0 is all there is
let surface_value = scene_nits / white; // tone-mapped to at most info.content_headroom()
```

Skathi doesn't hand out its own UI as a texture. For labels that belong inside your scene, draw them in your renderer; for UI over the scene, put elements over the `<sk-surface>`, and they blend as above, after your exposure.

## The display

`info().display` is a `SurfaceDisplay`: the screen the largest element showing the surface is on. `on_change` hears `SurfaceEvent::DisplayChanged` when it is first known, when it changes, and when that element moves to another screen; each element fires `surfacedisplaychange` for its own. While no element shows the surface, the last one known stays.

Brightness is in the surface's unit, where 1.0 is SDR white (paper white), on every platform:

| Field                          | Means                                                                                                                                                                                                                              |
| ------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `headroom`                     | the brightest value the screen shows now; 1.0 on an SDR screen                                                                                                                                                                     |
| `potential_headroom`           | the brightest it can show; on macOS at full brightness, on Windows the same as `headroom`                                                                                                                                          |
| `output_headroom`              | the brightest a frame reaches the screen with: `headroom` where the window can draw HDR, else 1.0                                                                                                                                  |
| `output_hdr`                   | whether the element's window draws HDR now (half-float swap chain or layer); see [HDR windows](#hdr-windows)                                                                                                                       |
| `sdr_white_nits`               | SDR white in nits, on Windows in HDR mode (the "SDR content brightness" slider); `None` elsewhere                                                                                                                                  |
| `peak_nits`, `full_frame_nits` | the screen's peak and full-screen luminance, where Windows knows it                                                                                                                                                                |
| `min_nits`                     | the darkest the screen shows, where Windows knows it; 0 on many OLED screens                                                                                                                                                       |
| `primaries`, `white_point`     | the screen's red, green and blue, and its white, as CIE 1931 xy, where Windows knows them                                                                                                                                          |
| `hdr`                          | Windows' HDR mode is on, or the macOS screen has EDR headroom                                                                                                                                                                      |
| `hdr_capable`                  | whether the display supports HDR, even when disabled. `None` if unknown                                                                                                                                                            |
| `refresh_hz`                   | Windows: the current mode's rate; macOS: the screen's maximum (`maximumFramesPerSecond`)                                                                                                                                           |
| `variable_refresh`             | macOS: whether the screen's refresh interval has a range (ProMotion, Adaptive-Sync); `None` on Windows                                                                                                                             |
| `refresh_period`               | the refresh period: on Windows, measured from Skathi's own vblank waits on the window's display; elsewhere, and until then, the nominal one from `refresh_hz`                                                                      |
| `last_vblank`                  | when the latest vblank was, in [`monotonic_ns`](#the-clock)'s clock, read as `info()` is called: never ahead of that moment, and at most `refresh_period` before it. It stays known once it was, through a refresh-rate change too |
| `revision`                     | how many times this surface's display was reported: compare it to see whether anything changed. 0 until `known`                                                                                                                    |
| `known`                        | `false` on Linux, and before the window first draws                                                                                                                                                                                |

1.0 as SDR white is what macOS EDR values already are, and how Windows composes SDR content in HDR mode: at the white level the user picked. On macOS `headroom` is 1.0 until a window on the screen asks for EDR, then what the system grants, which follows the brightness and, from macOS 26, goes no higher than the window's tag unless something else on the screen asks for more (see [HDR windows](#hdr-windows)). On Windows, `headroom` is the screen's peak over that white (`MaxLuminance` / SDR white), and a scRGB value, where 1.0 is 80 nits, is a surface value times `sdr_white_nits / 80`. In SDR mode it is 1.0.

The luminance range, the primaries and the white point describe the screen, not what reaches it. While `output_hdr` is `false` the window is 8-bit sRGB: a frame is cut at 1.0 and at BT.709, however bright and wide the screen is, so tone-map to `content_headroom()`, which is 1.0 when the window can't draw HDR. Windows fills these fields in with HDR switched off too, often with generic values such as 270 and 0.5 nits. Use them for tone and gamut mapping only when `hdr` is `true`. macOS doesn't report them.

`revision` goes up by one with every `SurfaceEvent::DisplayChanged`, and at no other time. Build your output LUT on the event, or keep the revision you built it for and compare it as you render. Moving a window to another monitor, switching HDR and dragging the brightness slider all count; a window that stays put reports nothing. Two surfaces count separately, and in `ui.display()` and `on_display_change` the number counts the window's own reports.

macOS sends nothing when the EDR headroom moves with the brightness, and Windows nothing when the SDR slider moves, so Skathi reads the display as it draws: on macOS every frame, on Windows the monitor and DXGI's state every frame and the display configuration once a second (at once on a move to another monitor or a display change). While a surface is visible and nothing else draws, it looks four times a second. A change smaller than 1 % is not reported. A level that keeps moving, as macOS's headroom does for a second or two after a window enters or leaves EDR, is reported at most every 200 ms and once more where it settles, so a producer that re-derives its tone mapping on each event is not run on every frame of the ramp. Only the reports are spaced: the clamp an HDR window paints a surface with follows the headroom every frame, while `content_headroom()`, like `info().display`, moves with the reports. `known`, `hdr`, `hdr_capable` and `output_hdr` are reported at once, and a `variable_refresh` change once it has held for 100 ms: macOS's refresh range can blink for a few milliseconds. Windows does not say whether a screen refreshes at a variable rate, and Linux reports nothing yet.

`refresh_period` and `last_vblank` are the display clock, so a player can aim at a vblank without a thread of its own: the next ones are `last_vblank + k × refresh_period`, for k ≥ 1. On Windows both come from the vblank waits of Skathi's vsync thread (`IDXGIOutput::WaitForVBlank`) on the window's display, which return within about 0.1 ms of its vblank, and are used while their rate matches the surface's screen. DWM's clock (`DwmGetCompositionTimingInfo`), which they came from before, follows one display only, and against another display of nearly the same rate it drifts through the whole refresh; it is now the fallback while the waits have not measured the display. `last_vblank` is the latest vblank already past on Windows too; before, it was usually the coming one. Elsewhere, and on a screen of another rate, `last_vblank` is carried forward from the last frame [`on_frame`](#knowing-when-a-frame-is-on-screen) saw shown. A refresh-rate change does not make it `None`: the last vblank known is carried forward at the new rate until the display is measured again. It is `None` only until the first vblank is known.

On Windows, `hdr_capable == Some(true)` with `hdr == false` means the screen can show HDR once the user enables it in Display settings. Skathi reads HDR support directly on Windows 11 24H2 and later, and uses Advanced Color support on older systems. On macOS it tests `potential_headroom > 1`. Pages can read `hdrCapable` on [each screen](/window-api/get-screen-details/) even without a surface.

### A video player

A player that tone-maps HDR video itself sizes its output to `info.content_headroom()`: `output_headroom` as the element's [`dynamic-range-limit`](/css/dynamic-range-limit/) allows it. With libmpv, whose linear output has 1.0 at its 203-nit reference white, that is `target-peak`; `display-fps-override` feeds its display-synced playback:

```rust
fn retarget(player: &mpv::Handle, info: &skathi::SurfaceInfo) {
    // 1.0 in the surface is SDR white, and mpv's reference white is 203 nits.
    let peak = 203.0 * info.content_headroom();
    player.set_property("target-peak", format!("{peak:.0}"));
    if let Some(hz) = info.display.refresh_hz {
        player.set_property("display-fps-override", format!("{hz:.3}"));
    }
}
```

On an SDR display `output_headroom` is 1.0, so mpv tone-maps HDR video down to SDR white, which is all a frame can show. On an HDR display it follows `headroom`, and the same code gives highlights the room the screen has, no more than `dynamic-range-limit` allows: `standard` keeps them at SDR white, `constrained` at twice it, and a `dynamic-range-limit-mix()` in between, mixed in stops. Render with `target-trc=linear` and `target-prim=bt.709` into an `RGBA16F` target to hand the frames over as [half floats](#half-float-frames).

`info.dynamic_range_limit` is the computed value itself, as weights of the three keywords, for a producer that applies it some other way: `dynamic_range_limit.headroom(display.headroom)` is the limit on the screen's own headroom. The value is the largest element's, and a change to it fires `SurfaceEvent::Changed`.

### Without a surface

A program that draws its picture outside `<sk-surface>`, in a native layer of its own, has no element to hear `surfacedisplaychange` from. It asks for the window's display instead:

```rust
let ui = skathi::Builder::new()
    .on_display_change(|window, display| {
        // On the UI thread: hand the values to the player and return.
        player.display_changed(window, display.potential_headroom, display.sdr_white_nits, display.peak_nits);
    })
    .spawn()?;

let now = ui.display(); // the main window's; `display_for(id)` for another
```

- The callback gets the window's Skathi ID and the same `SurfaceDisplay`: when it is first known, when a value changes, when HDR is turned on or off, and when the window moves to another screen. The reports are spaced as above.
- It runs on Skathi's UI thread. Keep it short.
- With the callback set, a shown window's display is read four times a second while nothing draws, as it is for a visible surface. Without it, `display()` holds what the window's last frame read.
- `output_headroom` and `output_hdr` describe Skathi's own window. A layer of your own decides by `hdr`, `potential_headroom` and the luminance fields: on macOS `headroom` stays 1.0 until something on the screen asks for EDR.

## Knowing when a frame is on screen

A present returning `Ok` means the frame is queued, not that anyone saw it. A player that keeps its own clock against the display (mpv's display-sync, a game engine's frame pacing) needs to know when each frame actually reached the screen, and which never did. Every present returns the frame's id, and `on_frame` reports what became of it:

```rust
use skathi::{FrameDropReason, FrameEvent, FramePrecision};

let surface = skathi::surface("player");
let _frames = surface.on_frame(|event| match event {
    FrameEvent::Presented { frame, shown_at, refresh_interval, precision } => {
        // `frame` was first on screen on the refresh that began at `shown_at` (ns).
    }
    FrameEvent::Dropped { frame, reason } => {
        // Superseded, Hidden, DeviceLost or Closed: it never reached the screen.
    }
});
let frame = surface.present_bgra(&pixels, w, h, stride)?; // the id that event carries
```

`present_bgra`, `present_bgrx`, `present_rgba16f`, `present_d3d11_texture`, `present_shared`, `present_shared_fenced` and `present_cv_pixel_buffer` return the id; `present_d3d12` and `present_metal_texture` return a `FramePresent` with the id and the release value. Ids increase per surface. The callback is `FnMut + Send`; reports go on until the `FrameWatch` it returns is dropped, and a surface nobody listens to costs nothing.

### What is guaranteed

- **One event per frame.** Each frame presented while a `FrameWatch` is held gets exactly one `FrameEvent`, `Presented` or `Dropped`, never none and never two. Frames presented before `on_frame` or after the last watch dropped are not reported.
- At app shutdown, Skathi resolves pending frames as `Dropped { reason: Closed }`. Further presents return `Err(SurfaceError::Closed)` without taking a frame or scheduling a copy.
- **In frame order.** A surface's events arrive in the order of their ids. A frame that is settled early (superseded at once, say) waits for the ones before it.
- **`Presented` once, on first display.** `shown_at` is the start of the refresh the frame first showed on; a frame left on screen is not reported again. It stayed until the next frame's `shown_at`, so the difference is how long it was held. `refresh_interval` is that refresh's actual distance from the one before, which is not the nominal period on a variable-refresh screen; `info().display.refresh_period` keeps the display's steady one.
- **`Dropped` says why:**

| `FrameDropReason` | When                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Superseded`      | a newer frame replaced it before it reached the screen: presented twice within a refresh, or before the window drew it. Reported as soon as that is known; a GPU frame counts as replaced once a newer one has finished copying, since until then the window may still show it. On macOS, a frame whose window present came back without a `presentedTime` counts as replaced only when a later present was aimed at the same refresh        |
| `Hidden`          | nothing showing the surface could be on screen (`info().visible` is false, or the window is minimised, covered or hidden): what was waiting drops then, and every present while hidden drops at once. On Windows this includes a covered window that has the focus, and every window while the system has turned the display off, where a present would otherwise come back as shown; `info().visible` turns false with the first such frame |
| `DeviceLost`      | the renderer lost its device: everything waiting drops, before `surfacelost`. On Windows a removed device drops them as soon as the removal is seen, before a new device exists                                                                                                                                                                                                                                                              |
| `Closed`          | the window showing it closed, or the app quit                                                                                                                                                                                                                                                                                                                                                                                                |

- **No timeout is needed.** A frame resolves when the display shows a window present carrying it, or when one of the above makes that impossible. Only a stalled UI thread, which draws no window, can hold a frame unresolved; a newer present still supersedes it at once.

On Windows the main window holds the newest ready D3D12 frame at the start of its refresh, before timers and animation callbacks run. A copy that finishes during those callbacks can be shown on the next refresh.

With `SK_LOG=sk_tree::surface::feedback=debug`, each `Superseded` frame logs its surface name, frame ID and the reason it lost its last chance to be shown. For per-frame timing, `SK_LOG=sk_tree::surface::feedback=trace,gpui_platform_windows::vsync=trace` also logs D3D12 copies, the frames chosen by each tick, window presents and Windows refreshes in the `monotonic_ns()` clock.

### Precision

`precision` says how `shown_at` was known:

| Platform                                                   | `Exact`                                                                                                                  | `Estimated`                                                                                                                                                                                                                                                                                                                    |
| ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Windows 11                                                 | DWM's own frame that carried the window present, and the vblank of the window's display it was shown on, at its QPC time | the present was ready within half a millisecond of a frame's start and nothing tells whether that frame or the next took it, or DWM noted the vblank only after a later frame's: placed on the refresh DWM composed it for                                                                                                     |
| Windows 10, or a window that flips straight to its display | the swap chain's frame statistics named the window present that showed it, and the refresh, at its QPC time              | the statistics lagged (DWM updates a composed window's only when it composes for the primary display) or stayed empty: placed as many refreshes after the first vblank following its GPU work as the last `Exact` frames took (one before, and until there are any), ±1 refresh; `refresh_interval` is then the nominal period |
| macOS                                                      | the drawable's `presentedTime`; `refresh_interval` is the nominal period                                                 | a drawable macOS hands back without a `presentedTime`, as it can at sparse presents and during a live resize, that no later present was aimed at the same refresh: placed on the refresh it was aimed at, the display link's target or, while the window is resized, a refresh after its present                               |
| Linux                                                      |                                                                                                                          | about a refresh after the window's tick                                                                                                                                                                                                                                                                                        |

A frame of a window that cannot be seen is `Estimated` on Windows, from a tenth of a second after it went out of sight at the latest. The system goes on taking the presents of a window other windows cover, and shows none of them. A window opened with `SK_WINDOW_FOCUS=never` starts behind every other one, so it is often covered: to measure frames, leave a part of it in sight. It needs no focus.

On Windows, gpui presents with `Present(0)` on a flip-model swap chain. Its vsync thread waited for each refresh in `DwmFlush`, which returns when DWM is done composing, anywhere in the refresh; it waits on the vblank of the display showing the first shown window (`IDXGIOutput::WaitForVBlank`), with `DwmFlush` as the fallback, so the tick keeps its place in the refresh, about 0.05 to 0.15 of it after the vblank, at low present rates too. DWM silently discards a present that a newer one replaced before its vblank. Skathi records which frame of each surface every window present carries, and its vsync thread reads the outcome every refresh while any frame waits, and once more after each present. On Windows 11 it reads DirectComposition's frame statistics (`DCompositionGetStatistics`, `DCompositionGetTargetStatistics`), which say when DWM started each of its frames and when each display showed it; Windows keeps the last 300, so a late read loses nothing. On Windows 10, and while Windows flips a window straight to its display on a hardware plane without DWM, it reads the swap chain's `GetFrameStatistics` (`PresentCount`, `PresentRefreshCount`, `SyncQPCTime`). DWM stamps those of a composed window with the primary display's refreshes, whichever display the window is on. A frame is `Presented` by the first window present the display showed that carried it; a present whose place in a DWM frame a newer one took was discarded. With the swap chain's statistics alone, so was one they skipped over, unless a refresh was free for it between its neighbours, in which case it is placed there as `Estimated`. While no frame waits, the vsync thread sleeps as before, so an idle window costs nothing.

### Threading

The callback runs on Skathi's vsync thread on Windows and on a thread of Skathi's own on macOS and Linux, never on the UI thread, and the UI's queue is never in the way: it comes about a refresh after the frame was shown. On Windows 11 DWM can note that only with its next frame: nearly all events came within three refreshes in our tests, and a frame DWM says nothing about is reported `Estimated` about eight refreshes after its window present. The vsync thread calls it after it has asked the windows to paint, and with [exact frame feedback](#exact-frame-feedback-on-windows) a thread of its own calls it. The vsync thread paces every window, so keep the callback short: record, signal, return. It may present, or drop its own watch. `Closed` events at quit are delivered on the thread that quits.

### The clock

`shown_at` and `info().display.last_vblank` are in `skathi::monotonic_ns()`'s clock, the one mpv's `mp_raw_time_ns` reads: QPC on Windows and `mach_absolute_time` on macOS, both in nanoseconds, and `CLOCK_MONOTONIC` on Linux. libmpv's own `mpv_get_time_ns` counts from an arbitrary start; take the offset between the two once.

### mpv: display-sync and report_swap

With the render API, libmpv draws each frame when told to and paces playback itself. `video-sync=display-resample` times frames to the display: it needs the refresh rate, and one iteration of its loop per refresh. After each frame it waits until `mpv_render_context_report_swap` is called, and it measures the display from when those calls come. So call it from the render thread, right after each render, and drive that thread from the display clock:

1. Set `display-fps-override` to `info().display.refresh_hz`, and again on `DisplayChanged`.
2. Once per refresh, wait for `MPV_RENDER_UPDATE_FRAME`, then sleep until the render should start, computed from `info().display.last_vblank` and `refresh_period`: early enough that the present lands near the middle of the refresh (see [when to render](#when-to-render)).
3. Ask libmpv what comes next with `MPV_RENDER_PARAM_NEXT_FRAME_INFO`. A repeat (`MPV_RENDER_FRAME_INFO_REPEAT` without `MPV_RENDER_FRAME_INFO_REDRAW`) is the frame already on screen: render with `MPV_RENDER_PARAM_SKIP_RENDERING` and present nothing. Anything else is rendered into the next texture and presented.
4. Call `report_swap` right after each render call, skipped or not. Use `on_frame` for statistics only.

```rust
use std::time::{Duration, Instant};
use skathi::{FrameDropReason, FrameEvent, SurfaceEvent};

let surface = skathi::surface("player");

mpv.set_property("video-sync", "display-resample");
if let Some(hz) = surface.info().display.refresh_hz {
    mpv.set_property("display-fps-override", format!("{hz:.3}"));
}
let _display = surface.on_change({
    let mpv = mpv.clone();
    move |_, event| {
        if let SurfaceEvent::DisplayChanged(display) = event {
            if let Some(hz) = display.refresh_hz {
                mpv.set_property("display-fps-override", format!("{hz:.3}"));
            }
        }
    }
});

// Statistics only: what reached the screen, and when.
let _frames = surface.on_frame(move |event| match event {
    FrameEvent::Presented { shown_at, refresh_interval, .. } => {
        stats.shown(shown_at, refresh_interval)
    }
    FrameEvent::Dropped { reason: FrameDropReason::Superseded, .. } => stats.late(),
    FrameEvent::Dropped { .. } => {}
});

// The render thread (`render` wraps mpv_render_context).
let mut render_time = Duration::from_millis(2); // measured below
loop {
    render.wait_for_frame(); // MPV_RENDER_UPDATE_FRAME
    let display = surface.info().display;
    // `None` only before the first vblank is known: render at once.
    if let (Some(vblank), Some(period)) = (display.last_vblank, display.refresh_period) {
        let p = period.as_nanos() as u64;
        let start = (0.5 - render_time.as_secs_f64() / period.as_secs_f64()).max(0.0);
        let first = vblank + (p as f64 * start) as u64;
        let now = skathi::monotonic_ns();
        let at = first + now.saturating_sub(first).div_ceil(p) * p;
        std::thread::sleep(Duration::from_nanos(at - now));
    }
    let next = render.next_frame_info(); // MPV_RENDER_PARAM_NEXT_FRAME_INFO
    if next.repeat && !next.redraw {
        render.skip(); // mpv_render_context_render with MPV_RENDER_PARAM_SKIP_RENDERING = 1
    } else {
        let began = Instant::now();
        let texture = ring.next();
        render.render_into(texture); // mpv_render_context_render on the shared device
        unsafe { surface.present_d3d11_texture(texture.as_raw()) }?;
        render_time = (render_time * 7 + began.elapsed()) / 8;
    }
    render.report_swap();
}
```

Calling `report_swap` from `on_frame`, as this page used to, does not work: libmpv waits for each report before its next iteration, and a frame's event comes when it is on screen, about 3 refreshes after its present on Windows and about 5 on macOS. libmpv's loop then runs at a fraction of the refresh rate, it estimates a display of 30 to 170 Hz, and plays slowly or keeps delaying frames. A report from `on_frame` only works where a present reaches the screen within a refresh. Presenting the repeats costs a copy and a window draw each refresh for nothing new on screen.

`last_vblank` is the latest vblank already past.

Reported this way, libmpv takes a frame to flip when its render returns, a constant few refreshes before it is seen. `shown_at` minus the time of the report says how much on a given machine; `audio-delay` can make up for it. One user measured 1.43 refreshes, 5.96 ms, at 240 Hz on Windows (a refresh more with [exact frame feedback](#exact-frame-feedback-on-windows)), and about 45 ms on a 120 Hz Mac; neither has been checked against real audio output. `crates/sk-app/examples/surface.rs` (`feedbackStart`, `feedbackStop`) presents at a fixed rate paced to `last_vblank` and prints every event and the cadence: 24 fps on a 165 Hz screen holds frames for 7, 7, 7, 7, 7, 7, 7 and 6 refreshes, over and over.

### When to render

A present is taken into the window by the window's next tick. On Windows the tick runs about 0.05 to 0.15 of a refresh after the vblank, and a present that lands near it races it: some frames make that tick and some the next, and frames that should be held evenly are held a refresh more or less. A present that lands near the middle of the refresh is clear of the tick on both sides, so start the render that much earlier, at `0.5 − render_time / refresh_period` of the refresh after the vblank.

Measured on one 165 Hz screen, the share of frames shown on the refresh they were meant for, by where in the refresh the render started:

| Render starts at | On the intended refresh |
| ---------------- | ----------------------- |
| 0.05             | 83–99 %                 |
| 0.3              | 95–97 %                 |

The rule also accounts for what has worked elsewhere: 0.05 for a 3–4 ms render on a 120 Hz Mac, and 0.3 for 2160p HDR frames at 240 Hz. Measure your render time on the machine it runs on, from the start of the render until the present returns, as the loop above does; a fixed start that suits one machine or one video can land on the tick on another.

How much the start matters depends on the machine. At 240 Hz, one user measured 93–97 % of frames on the intended refresh whether the render started at 0.05 or at 0.5 of the refresh. The frames that missed there were lost in DWM, not to the tick; see below.

### Low-latency presentation on macOS

Set `"window": { "lowLatencySurface": true }` in `sk.config.json` for the main window. For a separate player window, pass `lowLatencySurface={true}` to the Svelte `<SkWindow>` or `:low-latency-surface="true"` to the Vue component. Each window reads the option when it opens.

With the default Metal frame source and the option enabled, the first ready surface frame after a pause wakes its window immediately. For a Metal texture or IOSurface, this happens when the GPU copy completes. The window draws with `nextDrawable`, keeps display sync enabled, and resumes its display link. UI animation and continuous video follow `CAMetalDisplayLink` on macOS 14 and later, or `CVDisplayLink` on earlier systems.

The first frame is immediate. Subsequent frames less than 64 ms apart use the display link. After two consecutive gaps below 64 ms, a gap of at least 125 ms starts a new immediate frame. This keeps a single late decoded frame from switching the pacing of the window. Only ready frames from visible surfaces count. An unshown frame replaced by a later redraw still receives `Dropped(Superseded)`, including when both pictures have identical pixels. With the option off, the display link paces every frame.

An embedder that pins `NextDrawable` keeps paced frames on the layer's drawables and presents them with their Core Animation transaction, including during native fullscreen transitions. [Frame sources on macOS](/embedding/desktop/#the-frame-source-on-macos)

To compare modes on your display, run the macOS surface example test in `packages/test/specs/surface.spec.ts`. It plays at 24 and 60 fps, pauses for 250 ms and reports playback cadence and exact present-to-`shown_at` times after each pause. For individual frames, `SK_LOG=sk_tree::surface::feedback=trace,gpui_platform_macos::surface_pacing=trace` logs producer frame IDs, pacing decisions and Metal display-link target timestamps on the same monotonic clock.

### Exact frame feedback on Windows

On Windows, a frame presented in time can still reach the screen a refresh late. DWM starts composing a refresh when the first update for it arrives; when another application's window updated first, a window present that comes later in the same refresh waits for the next one. One user measured 1.7–4.1 % of frames late at 240 Hz, with another application animating at 25 Hz on the same desktop. On Windows 11 those frames are reported on the refresh that showed them. On Windows 10 they are reported `Estimated`, and on the refresh they missed: the vsync thread reads the swap chain's statistics as the vblank wait returns, before DWM has published them for that refresh.

`Builder::exact_frame_feedback(true)` has a thread of its own read each refresh's statistics once DWM has composed it (`DwmFlush`). Then:

- more `Presented` events are `Exact`, on Windows 10 by far, late frames included. This is best effort: a frame whose statistics do not come in time is still `Estimated`, so read each event's `precision`;
- no frame misses its refresh to another application's update;
- every window present reaches the screen one refresh later: 4.2 ms at 240 Hz, 16.7 ms at 60 Hz. A player can make up for it with `audio-delay`.

Measured by one user with mpv on a single 240 Hz display, with the swap chain's statistics alone:

|                                    | Default        | `exact_frame_feedback` |
| ---------------------------------- | -------------- | ---------------------- |
| Late frames, 24, 23.976 and 60 fps | 2.3–4.2 %      | 0 of 8736              |
| On the intended refresh            | 91.6–95.4 %    | 98.1–100 %             |
| `Estimated` frames                 | 75–81 %        | 0–0.7 %                |
| Event after `shown_at`             | 4.2 ms         | 0.15 ms                |
| Present to the desktop frame       | 0.65 refreshes | 1.55 refreshes         |

With several displays, each window's events are timed by the display it is on. The `Exact` share we measured on Windows 11 with the primary display and a second one at 165 Hz and a third at 60 Hz, for a surface at 24 fps, 60 fps and every refresh, on an idle machine and on a busy one:

| Window on           | Default   | `exact_frame_feedback` |
| ------------------- | --------- | ---------------------- |
| The primary, 165 Hz | 47–99.9 % | 88–100 %               |
| Another at 165 Hz   | 43–100 %  | 18–100 %               |
| Another at 60 Hz    | 63–91 %   | 71–97 %                |

DWM starts its frames on the primary display's vblanks, also those for other displays. The low shares are stretches where a window's presents kept finishing just as DWM started a frame, with nothing changing on the primary display: the frame a present reached cannot be told then, and those events are `Estimated`, at most a refresh off. A window on a hardware plane is timed by its own flips instead: 97–99.6 % at 60 fps and every refresh, on either 165 Hz display. On Windows 10 a window on another display than the primary gets mostly `Estimated` events, with the option on or off.

The option is off by default and applies to the whole process. It costs nothing while no frame waits for its event, and macOS and Linux ignore it.

## When a window's frames are on screen

`on_frame` follows one surface. `Handle::on_window_frame` follows what the windows themselves present, whatever is in them: a page, or an element your program paints. Use it to count the frames an animation or a scroll dropped:

```rust
use skathi::{PresentTiming, WindowFrameEvent};

let _frames = handle.on_window_frame(move |event| match event {
    WindowFrameEvent::Presented { shown_at, missed, timing, .. } => {
        stats.shown(shown_at, missed);
        if let PresentTiming::Estimated(reason) = timing {
            stats.estimated(reason);
        }
    }
    WindowFrameEvent::Dropped { .. } => stats.replaced(),
    _ => {}
});
```

- **`missed`** is the number of refreshes that repeated the frame before because this one came late. It is counted on the display's own refreshes, and only from the moment the window wanted a frame: while an animation or `requestAnimationFrame` runs, that is every refresh; after a rest, it is from the input or the change that ended it. A window with nothing new to show misses none, and neither does one Skathi draws at a lower rate on purpose or one that is off screen. A video or a Lottie animation has a frame rate of its own, so on its own it misses none. The sum over a scroll is its number of dropped frames.
- **`Dropped`** is a frame the next one replaced before any refresh. The refresh it was meant for is in the next frame's `missed`, so do not count it twice.
- **`timing`** is `Exact`, or `Estimated` with the reason:

| `EstimateReason` | What happened                                                                                                                                           |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `NotVisible`     | the window was covered by other windows, minimized, hidden or on another desktop. It was not on screen: `shown_at` is when it would have been           |
| `NoStatistics`   | the system said nothing about the frame                                                                                                                 |
| `Undecided`      | the frame was ready just as the compositor began one of its own, and nothing told whether that one or the next took it: `shown_at` can be a refresh off |
| `NotedLate`      | the system noted the time only after a later frame was shown: `shown_at` is the refresh the compositor made the frame for                               |

To compare two runs, look at their estimates first: each `Undecided` frame can put one missed refresh more or less into the sum.

The watch works from any thread and needs no surface and no focus. It costs nothing while the windows rest, and ends when you drop it. The callback runs on a thread of its own, about a refresh after the frame was shown; after a panic it is not called again. Frames that wait when a window closes or the app quits are `Dropped`; at quit the callback has a quarter of a second to take the last ones. Windows and macOS report window frames; on Linux it is never called. This API is unstable: it may change in a minor release.

## Device loss

When the GPU driver resets on Windows, Skathi recreates its device; on macOS the same happens if a window comes up on another GPU. Every surface drops its GPU frame, the elements fire `surfacelost` with `reason: "device"`, and a present with an old texture returns `SurfaceError::DeviceChanged`. CPU frames are not affected. For each replacement, `on_change` hears two events, in this order:

- **`SurfaceEvent::DeviceLost`: release.** Drop the device, fences and textures you have from the old one.
- **`SurfaceEvent::DeviceReady`: rebuild.** Get the device again, recreate your textures (or reopen shared ones), and present.

Key recovery on the device's `generation()`. It changes once per replacement and is final when `DeviceReady` arrives, so a producer that already rebuilt, for example after `DeviceChanged`, can compare generations and skip the work.

### A removed device on Windows

A driver reset (TDR), a driver update or a GPU that goes away removes the renderer's device. D3D12 makes no new device for that GPU while anything still references the removed one, so Skathi has everything let go of it before it makes the next:

1. At the next refresh, or the next GPU present if the app is idle, `on_change` hears `SurfaceEvent::DeviceLost`, the elements fire `surfacelost`, and every frame still waiting drops as `DeviceLost`. Those `Dropped` events can come some tens of milliseconds after `SurfaceEvent::DeviceLost`.
2. Until there is a new device, a GPU present returns `SurfaceError::DeviceChanged`, and `d3d11_device()`, `d3d12_device()`, `release_fence()` and opening a `SharedTexture` return `SurfaceError::NoDevice`. CPU frames still present.
3. Drop everything you have from the old device: `D3D11Device`, `D3D12Device`, `D3D12Fence`, and the textures and fences you made on it. Each `SharedTexture` already let go of what Skathi opened, so a present with it returns `DeviceChanged`; open it again later.
4. When there is a new device, `on_change` hears `SurfaceEvent::DeviceReady`. Get the device again and present as after any device loss.

A producer with a device of its own (libmpv, another process) keeps its device, but makes new shared fences, and opens each `SharedTexture` again with them. On some systems a fence the removed device had opened reads `u64::MAX` from the removal on, whatever is signalled after, and presents behind it come back `Busy`. A release fence value returned for a frame that dropped is never signalled: wait on it with a timeout.

Skathi keeps trying for about a minute. If no device can be made by then, the app says so (a message box when it runs on its own) and quits: the exe with exit code 1, and an embedded app's `Exit` has `clean: false`.

## Errors

| `SurfaceError`   | Means                                                                                                                                                                        |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `NotSupported`   | This platform or renderer has no such path; the message says which one to use                                                                                                |
| `NoDevice`       | No window has drawn yet, so there is no GPU device; try again after the first frame. Also while a removed device is being replaced; try again on `SurfaceEvent::DeviceReady` |
| `DeviceChanged`  | The device was recreated; recreate your GPU resources. Also for a GPU present while the device is removed                                                                    |
| `WrongDevice`    | The texture is from another device; share it instead                                                                                                                         |
| `Format`, `Size` | The frame's format is not one a surface takes, it is zero or oversized, or the buffer is too short                                                                           |
| `FormatMismatch` | The frame is BGRA8 and the surface is set to `Rgba16Float`, or the other way round                                                                                           |
| `Timeout`        | A keyed mutex or fence was not released in time; nothing was presented                                                                                                       |
| `Busy`           | Every texture of this surface is still in flight; drop the frame or wait                                                                                                     |
| `Closed`         | The app has closed. Stop presenting and release the producer's resources                                                                                                     |
| `Platform`       | A system call failed; the message carries its error                                                                                                                          |

## Platform support

| Platform | `<sk-surface>` | CPU frames | GPU textures on Skathi's device         | Shared textures                           | Video frames                     | Half-float frames                |
| -------- | -------------- | ---------- | --------------------------------------- | ----------------------------------------- | -------------------------------- | -------------------------------- |
| Windows  | yes            | yes        | D3D11, D3D12, shared wgpu with `webgpu` | NT handles, with a keyed mutex or a fence | no                               | CPU, GPU except shared wgpu      |
| macOS    | yes            | yes        | Metal, with an `MTLSharedEvent`         | IOSurfaces, with an `MTLSharedEvent`      | CVPixelBuffer: BGRA, 4:2:0, RGhA | CPU, every GPU path except 4:2:0 |
| Linux    | yes            | yes        | no                                      | no                                        | no                               | CPU                              |

Next: [GPU frames on Windows](/embedding/gpu-frames/), [GPU frames on macOS](/embedding/gpu-frames-macos/).
