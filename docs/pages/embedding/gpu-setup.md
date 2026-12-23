---
title: GPU setup
description: Pick the GPU the window draws with, list the ones the machine has, and turn on the Direct3D 12 debug layer, RenderDoc or PIX for one launch.
section: Embedding
order: 6.1
since: "0.15"
---

Skathi makes one GPU device for the whole program, with the first window. The page's WebGPU, your [own wgpu device](/embedding/native-frames/#a-wgpu-device-of-your-own) and every frame that stays on the GPU live on it. So a few things have to be settled before it exists, and the `Builder` is the place for them.

## Which GPU

On Windows, Skathi takes the first hardware GPU in the order Windows gives your program, and the software renderer (WARP) when no GPU supports Direct3D 12. On a laptop with two GPUs that is usually the integrated one. The user can change it for your program in Settings > System > Display > Graphics.

For a program with a heavy renderer, ask for the fast one:

```rust
let builder = skathi::Builder::new().gpu_preference(skathi::GpuPreference::HighPerformance);
```

| `GpuPreference`   | The window draws on                                               |
| ----------------- | ----------------------------------------------------------------- |
| `Default`         | The system's choice, as above                                     |
| `LowPower`        | The GPU that uses the least power: the integrated one on a laptop |
| `HighPerformance` | The fastest GPU: the discrete one on a laptop                     |
| `Adapter(luid)`   | One GPU from `skathi::gpu_adapters()`. Windows only               |

An app can ask for the same with [`"gpu"`](/sk-config/#gpu) in sk.config.json. The first of these that says something decides: the `--sk-adapter` launch flag, `SK_ADAPTER` in the environment, the `Builder`, sk.config.json. An embedder reads the flag only with [`desktop_launch(true)`](/embedding/desktop/#single-instance-and-deep-links), as its command line is its own otherwise. The variable always works.

### A GPU picker

`gpu_adapters()` lists what the machine has: name, vendor and device id, discrete, integrated or software, memory and LUID. It makes no device, so call it before `spawn()`:

```rust
use skathi::{Builder, GpuAdapter, GpuPreference};

/// `saved` is what your settings hold: the vendor, the device and the name.
fn on_saved_gpu(builder: Builder, saved: &(u32, u32, String)) -> Builder {
    let is_saved = |gpu: &GpuAdapter| (gpu.vendor_id, gpu.device_id, &gpu.name) == (saved.0, saved.1, &saved.2);
    match skathi::gpu_adapters().iter().find(|gpu| is_saved(gpu)) {
        Some(gpu) => builder.gpu_preference(GpuPreference::Adapter(gpu.luid)),
        None => builder,
    }
}
```

Save the ids and the name, not the LUID: Windows gives out new LUIDs after a restart or a driver update.

### What you got

A GPU that is missing or cannot make a device never stops the program. The window opens on the system's choice, and `active_gpu_adapter()` tells you why:

```rust
if let Some(gpu) = skathi::active_gpu_adapter() {
    println!("drawing on {}", gpu.adapter.name);
    if let Some(reason) = gpu.fallback {
        println!("not the GPU you picked: {reason}");
    }
}
```

It answers from [`Builder::setup`](/embedding/native-api/) on. After a [device loss](/embedding/native-frames/#device-loss) Skathi goes back to the same card. If it stays away for five seconds, the window comes back on another one and `fallback` says so.

### Other platforms

On Linux, `LowPower` and `HighPerformance` put a GPU of that kind first, ahead of the one the desktop is drawn with. If it cannot draw to the window, Skathi takes the next. `SK_ADAPTER` takes a part of the name there. On macOS the setting does nothing: a Mac with two GPUs draws on the integrated one, and Apple silicon has only one. The list and `active_gpu_adapter()` are empty on both.

## The debug layer

The Direct3D 12 debug layer has to be on before the first device, and stays on for the whole process. Make it a flag of your own program:

```rust
use skathi::{Builder, GpuDebug};

fn with_gpu_checks(builder: Builder) -> Builder {
    let wanted = std::env::args().any(|arg| arg == "--gpu-debug");
    builder.gpu_debug(GpuDebug::new().debug_layer(wanted))
}
```

`gpu_validation(true)` also checks shaders and resource states while the GPU runs them. It turns the layer on by itself, and everything gets much slower.

Messages go to the `log` crate under the target `d3d12`, and to an attached debugger. Without a logger of your own, Skathi prints the errors and warnings to stderr. On Windows 10 they come under `wgpu_hal`, while a wgpu device is alive.

The layer is part of Windows' optional feature "Graphics Tools". `skathi::gpu_debug_layer()` returns `Ok(())` when it is on, or the reason it is not.

If your program makes a Direct3D 12 device of its own, make it after `spawn()`: turning the layer on removes devices that already exist.

## RenderDoc and PIX

Both record a device only if their library was in the process before the device was made. Name the library, and Skathi loads it in time:

```rust
let debug = skathi::GpuDebug::new().capture_library(r"C:\Program Files\RenderDoc\renderdoc.dll");
let builder = skathi::Builder::new().gpu_debug(debug);
```

The path must be absolute and end in `renderdoc.dll` or `WinPixGpuCapturer.dll`. Started from RenderDoc or PIX, the program already has the library and needs no option.

Ask before you offer a "Capture frame" command:

```rust
match skathi::gpu_capture() {
    Ok(tool) => println!("{tool:?} is ready"),
    Err(reason) => println!("no capture: {reason}"),
}
```

- **RenderDoc**: call wgpu's `start_graphics_debugger_capture()` and `stop_graphics_debugger_capture()` on your device, around the frame you want.
- **PIX**: launch the program from PIX or attach to it and take the capture there. wgpu's two calls do nothing for PIX.

Your wgpu pass labels show up in the capture as event names. The window draws on the same Direct3D 12 device, so its work can be in there too.

Nothing here is loaded or turned on unless you ask. macOS and Linux have none of these tools, and the two functions say so when you asked for one.
