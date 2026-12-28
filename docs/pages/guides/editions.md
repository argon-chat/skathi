---
title: Editions
label: Editions
description: 'What a Skathi edition is, how an app picks one with "edition" in sk.config.json, what the desktop and iot editions carry, how code tells which APIs it has, the hosts of each edition and the licence of iot.'
section: Guides
group: Testing and shipping
order: 8.2
---

An edition is the set of APIs a Skathi host carries. An app picks one with a single key, and the host it runs on and ships in has exactly that set. Two editions ship:

- **desktop**, the default: the whole engine, for apps on Windows, macOS and Linux.
- **iot**: the same engine without the desktop services, for an app that is the interface of a Linux device, one app on screen with no desktop around it.

`mobile` is a reserved name; `sk dev` and `sk build` refuse it for now.

## Choosing an edition

Set `edition` in sk.config.json. Without it, the app is a desktop app.

```json title="sk.config.json"
{
  "name": "panel",
  "edition": "iot"
}
```

`sk dev`, `sk build` and `sk publish` then use that edition's host: the CLI downloads it the first time, as it does the desktop hosts. An app has one edition for every platform it is built for. [`edition`](/sk-config/#edition) in the sk.config.json reference lists the values.

## What each edition carries

The engine is the same: the renderer, CSS, text layout, the JS engine and your components behave the same in both editions. What differs is the set of system services around it.

| Part                                                                             | desktop        | iot                                  |
| -------------------------------------------------------------------------------- | -------------- | ------------------------------------ |
| Rendering, CSS, text, Canvas 2D                                                  | yes            | yes                                  |
| `fetch`, WebSocket, `localStorage`, IndexedDB, `navigator.clipboard`             | yes            | yes                                  |
| Web Audio, `<lottie>`                                                            | yes            | yes                                  |
| `<video>`                                                                        | yes            | yes, when GStreamer is on the system |
| `skathi:ffi`, `skathi:fs`, `skathi:process`                                      | yes            | yes                                  |
| `skathi:sqlite`                                                                  | yes            | yes                                  |
| `skathi:serial`, `skathi:hid`, `skathi:usb`                                      | yes            | yes                                  |
| `navigator.connection`, `skathi:network` with `TcpSocket`                        | yes            | yes                                  |
| Web Crypto Ed25519, X25519, ECDSA and ECDH (P-384, P-521; P-256 not recommended) | no             | yes                                  |
| Web Crypto ML-KEM (`encapsulateKey` and the rest) and ML-DSA                     | no             | yes                                  |
| WebGPU (`navigator.gpu`) and `skathi:gpu`                                        | yes            | no                                   |
| Spatial audio                                                                    | Windows        | no                                   |
| `appTray`, `appHotkeys`, `appNotifications`                                      | yes            | no                                   |
| File pickers, `<input type=file>`, Save As, native questions                     | yes            | no                                   |
| `navigator.share`, passkeys, `navigator.mediaSession`, app badge                 | yes            | no                                   |
| Screen capture (`appCapture`)                                                    | Windows, macOS | no                                   |
| Gamepads (`navigator.getGamepads`, `skathi:gamepad`)                             | yes            | no                                   |
| `<iframe>` (the system webview)                                                  | Windows, macOS | no                                   |
| Screen Wake Lock, power profile                                                  | yes            | no                                   |
| Linux: the Secret Service, desktop portals                                       | yes            | no; Wayland only                     |
| Devtools                                                                         | yes            | yes                                  |

> **Warning:** P-256 is not recommended. Its security is under review upstream, and no details have been published. P-256 keys still work, and the host logs this advice the first time an app uses one. Use P-384, Ed25519 or ML-DSA for signatures, and X25519 or ML-KEM for key agreement.

Without GStreamer, a `<video>` in the iot edition fires `error` and the rest of the app runs as usual. In the API reference, entries an edition leaves out carry a label such as <span class="edition-label edition-label-flag">Desktop only</span>; entries without a label are in every edition.

## How an app tells what it has

An API the edition leaves out is missing the way it would be in a browser that lacks it, so code that feature-detects for the web keeps working:

| Kind of API        | When the edition leaves it out                       | Example                                                                    |
| ------------------ | ---------------------------------------------------- | -------------------------------------------------------------------------- |
| A web standard     | The global is absent                                 | `navigator.gpu` is `undefined`, `getContext("webgpu")` returns `null`      |
| A Skathi object    | It is there with `available: false`; its calls throw | `appTray.available` is `false`, `appTray.set()` throws `NotSupportedError` |
| A `skathi:` module | It imports; its calls throw `NotSupportedError`      | `import { readBuffer } from "skathi:gpu"` loads, `readBuffer()` rejects    |

Test the API itself, as on the web:

```ts
if (navigator.gpu) {
  startGpuView();
} else {
  startCanvasView();
}
```

For logs and bug reports, `skathi:runtime` says which edition and which parts the host has:

```ts
import { runtime } from "skathi:runtime";

console.log(runtime.edition); // "desktop" or "iot"
console.log(runtime.features.has("webgpu"));
```

`sk build` warns when the app imports a `skathi:` module that the edition's host does not have, so a module that would only throw is found before the app ships.

### Permissions without dialogs

The iot edition has no dialogs, and a device often has no one in front of it to ask. A request for the microphone or the camera is answered from [`permissions.media`](/sk-config/#permissions.media) in sk.config.json: what it lists is granted, the rest is denied, and no window appears.

```json title="sk.config.json"
{
  "edition": "iot",
  "permissions": { "media": ["microphone"] }
}
```

## Hosts

| Edition | Hosts                                         | Licence                     |
| ------- | --------------------------------------------- | --------------------------- |
| desktop | Windows x64, macOS arm64, Linux x64 and arm64 | Apache-2.0 or MIT           |
| iot     | Linux x64 and arm64, under Wayland            | Business Source License 1.1 |

The iot host for arm64 is built for boards such as those with an RK3576-class SoC: ARMv8.0-A with NEON and a GPU with a Vulkan 1.1 driver. The x64 host is there to develop and test on a PC. Both need the same CPU and glibc as the desktop Linux hosts: [CPU requirements](/guides/system-requirements/#cpu-requirements).

## The licence of the iot edition

Skathi, its engine and the desktop hosts are under Apache-2.0 or MIT. The iot host is built from the `iot/` directory of the repository, which is under the [Business Source License 1.1](https://github.com/argon-chat/skathi/blob/master/iot/LICENSE). `sk build` says so once when it builds an iot app.

- The source is public. Development, evaluation and prototypes are free for anyone.
- Production use is free for personal and non-commercial projects, and for products whose complete source is public under an OSI-approved licence.
- Commercial use needs a Business licence: $499 per year per product line, for any number of devices and the whole team. It is counted per product line, not per device or per developer, and nothing on the device checks it. Enterprise and OEM terms are by contract. To buy a licence or discuss terms, write to [sales@skathi.land](mailto:sales@skathi.land).
- Each version becomes Apache-2.0 four years after it is published.
