---
title: System requirements
label: System requirements
description: The oldest Windows, macOS and Linux an app runs on, the CPU and GPU it needs, the APIs that ask for a newer Windows, and what changes when Skathi is embedded in your own executable.
section: Guides
group: Testing and shipping
order: 7.5
---

What a machine needs to run an app built with the official hosts:

|             | System                                | CPU                                      | GPU                                      |
| ----------- | ------------------------------------- | ---------------------------------------- | ---------------------------------------- |
| Windows x64 | Windows 10 version 1809 (build 17763) | [x86-64-v3](#cpu-requirements)           | Direct3D 12, or none (software renderer) |
| macOS arm64 | macOS 13                              | Apple silicon                            | The Mac's own, through Metal             |
| Linux x64   | glibc 2.35, such as Ubuntu 22.04      | [x86-64-v3](#cpu-requirements)           | A Vulkan driver                          |
| Linux arm64 | glibc 2.35, such as Ubuntu 22.04      | [ARMv8.0-A with NEON](#cpu-requirements) | A Vulkan driver                          |

Skathi inside an executable of your own has the same systems and GPUs, and partly its own rules: see [Embedded apps](#embedded-apps).

## Windows

Windows 10 version 1809 includes Windows 10 LTSC 2019 and Windows Server 2019. Older versions are not supported: where Windows lacks a function the app links, it reports a missing entry point or DLL and starts none of the app. An installer says so earlier: an [MSIX](/guides/packaging/#windows-msix) refuses a Windows older than `minVersion`, which is 1809 by default, and an [NSIS setup](/guides/packaging/#windows-nsis) one older than 1809.

A few features need more than 1809. The app starts without them, and each one answers for itself:

| Feature                                                                                                                | Needs           | On an older Windows                                                                |
| ---------------------------------------------------------------------------------------------------------------------- | --------------- | ---------------------------------------------------------------------------------- |
| [Passkeys](/web-platform/passkeys/)                                                                                    | Windows 10 1903 | `create()` and `get()` reject with `NotSupportedError`                             |
| Connection details of [`skathi:network`](/std/network/)                                                                | Windows 10 2004 | `online` reads `true`, `internet` reads `"unknown"`                                |
| [`contentProtection`](/window-api/sk-window-content-protection/)                                                       | Windows 10 2004 | A capture shows the window black instead of leaving it out                         |
| [`<video>`](/elements/video/) frames that stay on the GPU                                                              | Windows 10 2004 | The video plays, and its frames are copied through memory                          |
| Direct3D 11 [frames of an embedder](/embedding/gpu-frames/) through `d3d11_device()`, a keyed mutex or a legacy handle | Windows 10 2004 | `SurfaceError::NoDevice`; textures shared with a fence and Direct3D 12 frames work |
| [`corner`](/window-api/corner/) and the snap layouts of a custom title bar                                             | Windows 11      | Square corners, no snap layouts                                                    |
| [`mica` and `mica-alt`](/guides/windows/)                                                                              | Windows 11 22H2 | `acrylic`                                                                          |

`<iframe>` needs the WebView2 runtime, which ships with Windows 11 and current Windows 10. On an older or a server Windows, [install it](https://developer.microsoft.com/microsoft-edge/webview2/) with the app.

## macOS

Apps need macOS 13 and Apple silicon. To ask for a newer macOS, set [`macos.minimumSystemVersion`](/sk-config/#macos.minimumSystemVersion): it goes into the bundle, and macOS tells the user when theirs is too old.

## Linux

A program runs on the glibc it was built with and on newer ones. The official hosts are built on Ubuntu 22.04: [the distributions they run on](/guides/packaging/#which-distributions-it-runs-on), and the system libraries they expect.

The [local Mini AOT toolchain](/guides/aot/#building-on-linux-x64) targets Linux x64. The app needs the same ICU major version as the host used for the build.

The [iot edition](/guides/editions/) needs the same CPU and glibc, a Wayland compositor and a Vulkan 1.1 driver.

## CPU requirements

The official Windows and Linux x64 hosts require **x86-64-v3** on the machine that runs them. Intel Core first reached this level with Haswell (2013), and AMD with Excavator (2015). Examples include the Core i5-4570, FX-8800P and first-generation Ryzen. A VM must expose the complete v3 instruction set to the guest, including AVX2, BMI2 and FMA. [Processor compatibility](https://developers.redhat.com/articles/2024/01/02/exploring-x86-64-v3-red-hat-enterprise-linux-10)

The official Linux arm64 host requires **ARMv8.0-A with NEON** (Advanced SIMD), and no later extension.

Skathi supports processor generations in prebuilt hosts for up to ten years from their introduction. Older processors can continue running releases whose instruction set they support. From 2030 onward, we plan to move Windows and Linux x64 prebuilds to **x86-64-v4**, which adds AVX-512 F, BW, CD, DQ and VL. AMD Zen 4 implements v4. Intel Alder Lake client processors, including the Core i5-12600K, lack official AVX-512 support, so they also fall outside the planned baseline. [x86-64 microarchitecture levels](https://gitlab.com/x86-psABIs/x86-64-ABI/-/blob/master/x86-64-ABI/low-level-sys-info.tex) · [Intel's Alder Lake AVX-512 guidance](https://www.intel.com/content/www/us/en/support/articles/000089918/processors.html)

## GPU requirements

- **Windows:** a graphics adapter with a Direct3D 12 driver (WDDM 2.0 or later) and feature level `11_0`. Without one, the app draws with WARP, the software renderer of Windows, which runs on the CPU and is slower. When WARP fails as well, a message asks the user to update the graphics driver, and the app exits.
- **Linux:** a Vulkan driver. A machine without one can use Mesa's lavapipe (`mesa-vulkan-drivers`), which draws on the CPU. OpenGL is not supported.
- **macOS:** every Mac with Apple silicon qualifies.

## Embedded apps

When Skathi is a [library in your program](/embedding/overview/), the executable is yours, and so is its minimum. Skathi sets the floor, and your code and your build can only raise it.

| What               | Who decides                                   | The lowest you can go                                              |
| ------------------ | --------------------------------------------- | ------------------------------------------------------------------ |
| Windows version    | Skathi's imports, then yours                  | Windows 10 1809, whichever [features](/embedding/features/) are on |
| macOS version      | `MACOSX_DEPLOYMENT_TARGET` of your build      | 13.0                                                               |
| Linux distribution | The glibc of the machine you build on         | 2.35: build on Ubuntu 22.04                                        |
| CPU, x64           | Your `target-cpu`, and the prebuilt libraries | x86-64-v3 with the `lottie` feature, x86-64-v2 without it          |
| CPU, arm64         | Your `target-cpu`                             | ARMv8.0-A with NEON on Linux, Apple silicon on macOS               |
| GPU                | Skathi's renderer                             | As [above](#gpu-requirements)                                      |

### Windows version

Windows resolves the imports of an executable before `main`, and Skathi's are among yours. So where Windows lacks one of them, the whole program fails to start, even if it would open no window. A program that must do something on a Windows older than 1809, such as an installer or a service, keeps that part in an executable without Skathi.

Functions newer than 1809 are never imported: Skathi looks them up when they are first used, and an app that calls one on an older Windows gets the error from the [table above](#windows), not a crash. Do the same in your own code. A call through the `windows` crate or a `#[link]` block is an import, and one newer function raises the minimum of the whole program. Look such functions up with `GetProcAddress`.

Skathi does not check the version for you. Set the minimum in your installer, or let your MSIX manifest do it.

### macOS version

Set `MACOSX_DEPLOYMENT_TARGET=13.0` or later when you build, and the same version as `LSMinimumSystemVersion` in your `Info.plist`.

### Linux distribution

Build on the oldest distribution you want to support, in a container for example. On an older glibc the program stops at once with `version 'GLIBC_2.xx' not found`.

### CPU

Skathi's Rust code is compiled with your flags, and without any, rustc targets the original x86-64. The JavaScriptCore prebuilt asks for x86-64-v2 (2008 and later), and the ThorVG prebuilt behind the `lottie` feature for x86-64-v3. With `SK_THORVG_FROM_SOURCE=1` the build compiles ThorVG on your machine instead, without that requirement.

If your users have the CPU, ask for v3 as the official hosts do. Layout, styles and painting are compiled code, and gain from it:

```toml title=".cargo/config.toml"
[target.'cfg(target_arch = "x86_64")']
rustflags = ["-C", "target-cpu=x86-64-v3"]
```

The runtime packages of the [.NET host](/embedding/dotnet/) are compiled by us, and have the requirements of the official hosts.

### GPU

A GPU is needed from the first window on, so a program can start, and run without a window, on a machine that has none. If neither a GPU nor WARP works at that point, Skathi shows its message and ends the process with exit code 1. [`gpu_adapters()`](/embedding/gpu-setup/#a-gpu-picker) lists the adapters without making a device, for a check of your own before `spawn()`.

Frames you [present from another device](/embedding/gpu-frames/) must come from the adapter Skathi draws on. WARP may be unable to use the textures of a hardware decoder.
