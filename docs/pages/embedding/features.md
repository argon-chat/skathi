---
title: Features and size
label: Features and size
description: Every Cargo feature of the skathi crate, what the app loses with it off, and what it costs in exe size, crates and build-time downloads. With feature sets for a UI-only program, a media app and a background tool, and a CI check of what you linked.
section: Embedding
order: 8.5
---

The default features give your exe everything Skathi's own host has. Most programs use a fraction of it: a settings window needs no video player, a sync client no WebGPU. Each subsystem is a Cargo feature of `skathi`, and turning one off takes its crates out of the build, its downloads and native compiles out of `cargo build`, and its code out of the exe.

```toml title="Cargo.toml"
[dependencies]
skathi = { version = "0.15", default-features = false, features = ["prod", "types", "storages", "clipboard"] }
```

`default-features = false` drops everything; list what the app uses. Features are additive across your dependency graph, so one crate that depends on `skathi` with the defaults turns them back on for all.

## When a feature is off

Nothing pretends. An app built for a browser checks what exists, and Skathi answers truthfully:

- **A web API is absent.** `typeof localStorage === "undefined"`, `navigator.clipboard` is `undefined`, `AudioContext` and `navigator.gpu` do not exist. Feature detection written for browsers takes its fallback path.
- **An element is an empty box.** `<video>`, `<lottie>`, `<sk-sticker>` and `<iframe>` keep their CSS box, so layout does not shift, and draw nothing. The first one the app creates prints one console warning that names the feature, for example:

  ```text
  [skathi compat] <video> plays nothing: this app's host was built without Skathi's `video` feature.
  Enable it in the `skathi` dependency's features to use <video>.
  ```

  `<video>` also reads as a media element with nothing loaded (`readyState` 0, `canPlayType()` returns `""`), and `<iframe>` fires `error`.

- **An app API says it is unavailable.** `appHotkeys.available` is `false`, as on a platform without global hotkeys, and `setBindings` throws `NotSupportedError`.

Nothing panics, and the same payload runs on a full host and on a trimmed one.

## The features

Sizes are the release exe of a minimal embedder on Windows x64, a `main` that spawns the app and waits, built with the size profile from [Shipping](/embedding/shipping/#binary-size): opt-level `"s"` with the Skathi crates at 3, thin LTO, `rust-lld`. "Exe" is what removing that one feature from the defaults takes off the exe (or, for the features that are off by default, what turning it on does); "Crates" is how many packages leave `cargo tree` for Windows, build dependencies included. 1 MB is 10⁶ bytes.

With every default feature on, the exe is **101.5 MB** and the graph **460 crates**. With all of them off but `prod`, it is **84.9 MB** and **354 crates**; add `icu-root` and `no-devtools` and it is **74.0 MB**.

| Feature           | Default | What the app gets                                                                                                                 | With it off                                                                             | Exe     | Crates | At build time                                                                             |
| ----------------- | ------- | --------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- | ------- | ------ | ----------------------------------------------------------------------------------------- |
| `prod`            | on      | Runs a payload                                                                                                                    | The exe boots the dev output in `SK_DIST` ([dev loop](/embedding/dev-loop/))            |         |        |                                                                                           |
| `types`           | on      | `sk types` reads your native modules' TypeScript from the exe                                                                     | Modules work; `sk types` says the exe was built without it                              | −0.7 MB | −5     | specta                                                                                    |
| `audio`           | on      | [Web Audio](/web-platform/web-audio/), `navigator.mediaDevices`, `getUserMedia`                                                   | All three are absent                                                                    | −5.1 MB | −57    | firewheel, cpal, symphonia                                                                |
| `spatial-audio`   | on      | [Spatial audio](/web-platform/spatial-audio/): `panningModel = "spatial"` on Windows                                              | `"spatial"` is ignored and `AudioContext.spatialAudio` is absent                        | −0.1 MB | −1     | none                                                                                      |
| `storages`        | on      | [localStorage](/web-platform/local-storage/), sessionStorage, `appStorage`, cookies on disk                                       | `localStorage` is undefined, `appStorage` inert; cookies and IndexedDB last for the run | −1.1 MB | −1     | none                                                                                      |
| `clipboard`       | on      | [`navigator.clipboard`](/web-platform/async-clipboard/)                                                                           | `navigator.clipboard` is undefined; copy and paste in text fields still work            | −0.2 MB | −1     | none                                                                                      |
| `indexeddb`       | on      | [IndexedDB](/web-platform/indexed-db/) and `navigator.storage`, encrypted SQLite on disk                                          | `indexedDB` is undefined                                                                | −1.4 MB | 0      | with `storages`: downloads SQLite3 Multiple Ciphers and compiles it (C)                   |
| `webgpu`          | on      | [WebGPU](/web-platform/webgpu/)                                                                                                   | `navigator.gpu` is undefined                                                            | −5.3 MB | −26    | wgpu                                                                                      |
| `lottie`          | on      | `<lottie>` and `<sk-sticker>` (Lottie JSON, `.tgs`, and WebM with `video`)                                                        | Both are empty boxes and warn once                                                      | −2.9 MB | −9     | downloads a prebuilt ThorVG (C++), cached; compiles it when the download fails            |
| `video`           | on      | OS playback for [`<video>` and `<audio>`](/elements/video/), WebM stickers with `lottie`                                          | `<video>` warns once, `<audio>` is silent, WebM stickers fire `error`                   | −0.6 MB | −3     | with `lottie`: compiles libvpx's VP9 decoder (C)                                          |
| `hotkeys`         | on      | [`appHotkeys`](/app-api/app-hotkeys/) and `skathi::hotkeys`                                                                       | `appHotkeys.available` is `false`; `skathi::hotkeys` does not exist                     | −0.3 MB | −1     | none                                                                                      |
| `webview`         | on      | `<iframe>`, a document in the system webview under the app                                                                        | `<iframe>` is an empty box, fires `error` and warns once                                | −0.1 MB | −4     | webview2-com on Windows, objc2-web-kit on macOS                                           |
| `icu-root`        | off     | Links only ICU's root locale; the rest can ship as `icu.skpk`                                                                     | Every locale is in the exe                                                              | −9.1 MB | 0      | writes `icudt<NN>l.dat` (12 MB) beside the exe, for `sk build` to cut `icu.skpk` from     |
| `no-devtools`     | off     | Compiles out the devtools protocol, the inspector and F12                                                                         | Present; they start off for a payload published without devtools                        |         |        | none                                                                                      |
| `debugger`        | off     | On Windows and macOS, [the debugger](/embedding/dev-loop/#the-debugger) of the devtools, once `Builder::allow_debugger` allows it | `sk ctl debug` and Sources say that the host was built without it                       |         |        | none                                                                                      |
| `battery`         | off     | The Battery Status API                                                                                                            | `navigator.getBattery` is absent                                                        |         |        | none                                                                                      |
| `process`         | off     | [`skathi:process`](/std/process-spawn/): the programs `Builder::allow_process` lists                                              | `Process.spawn()` throws `NotSupportedError`; no spawning code is linked                |         |        | none                                                                                      |
| `fs`              | off     | [`skathi:fs`](/std/fs/): the app's folders and the paths `Builder::allow_fs_read` and `allow_fs_write` list                       | Every `fs.*` call rejects with `NotSupportedError`; `dirs` and `Path` stay              | +0.3 MB | 0      | none                                                                                      |
| `serial`          | off     | [`skathi:serial`](/std/serial-open/): the serial ports `Builder::allow_serial` lists                                              | `serial.open()` rejects with `NotSupportedError`; no port code is linked                |         |        | none                                                                                      |
| `sockets`         | off     | [`TcpSocket`](/std/tcp-socket-connect/) of `skathi:network`: the hosts `Builder::allow_network` lists                             | `TcpSocket.connect()` rejects with `NotSupportedError`; no socket code is linked        |         |        | none                                                                                      |
| `runtime-shaders` | off     | Compatibility flag. The renderer loads a precompiled shader set.                                                                  | The renderer loads the same precompiled shader set.                                     |         |        | none                                                                                      |
| `native-aot`      | off     | Loads native application images on Windows x64 and macOS arm64                                                                    | Runs app source or cached bytecode                                                      |         |        | `REDJS_AOT_BUILTIN_TABLE_DIR`                                                             |
| `no-jit`          | off     | Links JavaScriptCore without JIT and requires a native image on Windows and macOS                                                 | Includes the JIT compiler                                                               |         |        | `REDJS_NO_JIT_DIR`, from `bun scripts/aot/no-jit.ts --out <dir> --remove JIT`             |
| `no-wasm`         | off     | Leaves out WebAssembly as well as the JIT                                                                                         | Includes WebAssembly                                                                    |         |        | `REDJS_NO_JIT_DIR`, from `bun scripts/aot/no-jit.ts --out <dir> --remove JIT,WebAssembly` |

Removed together, the optional features save 16.5 MB, a little less than the column adds up to: some code serves more than one of them.

The `fs` figure is from the release `sk-app` host with Skathi's own release profile, the defaults with and without `fs` (114.8 MB and 114.6 MB), not from the minimal embedder.

What every build needs whatever the features: the JavaScriptCore prebuilt (a download of 50 to 75 MB, about 300 MB unpacked on Windows, cached), mimalloc, and on Windows the MSVC tools and `clang-cl`. None of the features above adds CMake, nasm or another toolchain: ThorVG, libvpx and SQLite are compiled by `cc` with the C and C++ compiler the build already needs.

On a clean target directory, with the JavaScriptCore prebuilt and the ThorVG archive already in their caches, the release build of that embedder took 3 min 39 s with the defaults and 2 min 36 s with everything off but `prod`, on a 24-thread machine. The second one fetches and compiles no ThorVG, libvpx or SQLite: their crates are not in the graph, and without `indexeddb` the engine's build script skips SQLite.

### Platform notes

- **`spatial-audio`** renders objects on Windows only, through the spatial sound format the user turned on for the device; on macOS and Linux, and without such a format, `"spatial"` panners render with HRTF and `spatialAudio.reason` says why.
- **`webview`**: `<iframe>` runs in WebView2 on Windows (it ships with Windows 11 and current Windows 10) and in WKWebView on macOS. Where the system has no webview Skathi can use, it is an empty box with or without the feature; [`<iframe>`](/elements/iframe/#platforms) lists the platforms.
- **`video`** decodes with the OS: Media Foundation on Windows, AVFoundation on macOS, GStreamer on Linux, loaded at run time so the exe starts without it. The codecs are the machine's, not the feature's.
- **`storages`** on Linux brings the Secret Service client, and on macOS the Keychain and `ring`.
- **`hotkeys`** on macOS needs the Accessibility permission at run time.

The numbers in the table are measured on Windows. The crates behind a feature are the same on every platform, so what turns off is the same; the sizes are not.

### WebGPU devices and shader sets

Skathi makes the wgpu devices behind `navigator.gpu` itself, sharing the renderer's GPU where it can and on an adapter of their own where not; an embedder does not hand it one. Each device asks for wgpu's `Features::PASSTHROUGH_SHADERS` and `Features::PIPELINE_CACHE` where the adapter has them. JS never sees these two in `adapter.features` or `device.features`.

[Shader sets](/guides/gpu-shaders/) that an app imports from `.slang` files run their precompiled blobs only on a device with `PASSTHROUGH_SHADERS`, and from their WGSL on any other; the result on screen is the same. The host runs only blobs translated by its own naga version and binding scheme, and logs a warning and runs the WGSL for others, so build the payload with the sk that matches the host. Without the `webgpu` feature, `loadShader()` throws `NotSupportedError`.

Two environment variables change this at run time:

| Variable                  | Effect                                                                                                                                                                  |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SK_GPU_PASSTHROUGH=0`    | Every shader set runs from its WGSL, blobs or not.                                                                                                                      |
| `SK_GPU_PIPELINE_CACHE=0` | A Vulkan device keeps no pipeline cache. With `storages` it keeps one in `cache/shaders/pipelines` of the data folder ([`data_dir`](/embedding/shipping/#the-profile)). |

## What stays

Some parts look optional and are not features, because the core needs them or they cost too little to be worth a switch:

- **`--shading` effects** (sk-effects): the effect registry is part of the CSS engine, and its shaders are checked in as text (about 160 KB of source); nothing is compiled at build time.
- **Image downscaling** (sk-resample): `<img>` uses it to keep large images small in memory.
- **Single instance, deep links, `appShell`** (sk-desktop) and **permissions** (sk-permissions) are part of the embedding API.
- **The SDK's own text** (sk-locale): a few KB of strings for the consent and crash dialogs.

## Desktop services

The facade enables `tray`, `notifications`, `dialogs`, `share`, `webauthn`, `media-session`, `capture`, `network`, `badge` and `power` by default. Each feature enables the corresponding desktop service in the host. An embedder using `default-features = false` can select these individually. For example, enable `tray` to import `skathi::tray`, `dialogs` for native file dialogs and `power` for screen wake locks.

## Recipes

### A UI-only embedder

Forms, lists, settings, a dashboard: the app is HTML and CSS, the logic is in your Rust. Keep storage so the app remembers its state, and the clipboard for copy buttons:

```toml title="Cargo.toml"
[dependencies]
skathi = { version = "0.15", default-features = false, features = ["prod", "types", "storages", "clipboard"] }
```

For the release build, also `icu-root` (if the app formats in one language, or ships `icu.skpk`) and `no-devtools`. Measured: 86.0 MB and 361 crates as listed, 75.2 MB with those two.

`no-devtools` and `"publishDevtools"` in the app's `sk.config.json` are separate switches. A payload published without devtools starts with no port open. On a host with a JIT, `SK_DEVTOOLS=1` or `appDevtools.enable()` can still turn them on. A no-JIT host requires `"publishDevtools": true` in the payload. The [native inspector](/embedding/dev-loop/#devtools) runs from your executable. Only a host built with `no-devtools` has none to turn on. See [release builds](/devtools/release-builds/#release-builds).

### A media-heavy app

A player, a chat client with stickers, a visualiser. Start from the defaults and drop what the app does not touch:

```toml title="Cargo.toml"
[dependencies]
skathi = { version = "0.15", default-features = false, features = [
    "prod", "types", "storages", "clipboard", "indexeddb",
    "audio", "video", "lottie", "webgpu",
] }
```

That is 101.1 MB and 454 crates, close to the defaults: the media engines are most of what is optional. `video` on its own enables `<video>` and `<audio>` playback. WebM stickers use libvpx when both `video` and `lottie` are enabled. If your own Rust renders the video (libmpv, a game engine), you may not need `video` at all: [`<sk-surface>`](/embedding/native-frames/) works in every feature set.

### A headless-ish tool

A background service with a tray icon, global hotkeys, and a window that opens now and then. Start it hidden with `Builder::visible(false)` and show it from the tray:

```toml title="Cargo.toml"
[dependencies]
skathi = { version = "0.15", default-features = false, features = ["prod", "types", "storages", "tray", "hotkeys"] }
```

See [Window, tray and hotkeys](/embedding/desktop/) for the Rust API.

## Check in CI what you linked

A dependency added later can turn a feature back on, since features unify across the graph. Two `cargo tree` commands catch it.

What `skathi` was built with:

```sh
cargo tree -e features -i skathi --target x86_64-pc-windows-msvc
```

Fail the build when a subsystem you dropped is back. `cargo tree -i` exits with an error when the crate is not in the graph:

```sh title="ci/check-features.sh"
#!/bin/sh
status=0
for crate in sk-thorvg-sys sk-vpx-sys sk-video sk-webview wgpu firewheel; do
  if cargo tree -e normal,build -i "$crate" --target x86_64-pc-windows-msvc >/dev/null 2>&1; then
    echo "linked, but should not be: $crate"
    cargo tree -e features -i "$crate" --target x86_64-pc-windows-msvc | head -20
    status=1
  fi
done
exit $status
```

| Crate           | Comes with         |
| --------------- | ------------------ |
| `sk-thorvg-sys` | `lottie`           |
| `sk-vpx-sys`    | `lottie` + `video` |
| `sk-video`      | `video`            |
| `sk-webview`    | `webview`          |
| `sk-hotkeys`    | `hotkeys`          |
| `sk-audio`      | `spatial-audio`    |
| `sk-storage`    | `storages`         |
| `sk-clipboard`  | `clipboard`        |
| `wgpu`          | `webgpu`           |
| `firewheel`     | `audio`            |
| `specta`        | `types`            |

The second half of the check is the exe itself: record its size in CI and fail on a jump you did not expect.

Next: [Shipping](/embedding/shipping/).
