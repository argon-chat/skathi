---
title: Workers
label: Workers
description: Run long JavaScript work off the UI thread with Web Workers. Creating one, messages and transfer, MessageChannel, what a worker's scope has, errors, what a worker costs and how it runs in an AOT build.
section: Guides
group: Performance
order: 6.8
status: experimental
---

Your app's JavaScript, layout and paint take turns on [one thread](/architecture/#what-the-ui-thread-means-for-your-code). A `Worker` runs a script on a thread of its own, so a long computation (parsing a large file, searching many records, an emulator's loop, pixel math) does not hold a frame.

Workers are experimental: what is described here works, and the limits listed below may move.

Before you reach for one, check whether the work is JavaScript at all. A lot already runs beside the UI thread without a worker: `fetch()` and WebSockets, image decoding, every [`skathi:fs`](/std/fs/) call, [`skathi:image`](/std/image/) decoding and encoding, the `…Async` functions of [`skathi:text`](/std/#skathitext), `nonblocking` calls of [`skathi:ffi`](/std/dlopen/) and `#[task]` methods of [native modules](/embedding/native-modules/). A worker pays off when the slow part is your own code.

## Create one

A worker is a file of its own:

```ts
// src/primes.worker.ts
declare const self: DedicatedWorkerGlobalScope<number, number>;

self.onmessage = (event) => {
  const limit = event.data;
  const composite = new Uint8Array(limit + 1);
  let count = 0;
  for (let i = 2; i <= limit; i++) {
    if (composite[i]) continue;
    count++;
    for (let j = i * i; j <= limit; j += i) composite[j] = 1;
  }
  self.postMessage(count);
};
```

The page starts it and talks to it:

```ts
const worker = new Worker<number, number>(new URL("./primes.worker.ts", import.meta.url), { type: "module" });
worker.onmessage = (event) => console.log(`${event.data} primes`);
worker.postMessage(50_000_000);
```

A `?worker` import, as in Vite, does the same:

```ts
import PrimesWorker from "./primes.worker.ts?worker";

const worker = new PrimesWorker<number, number>({ name: "primes" });
```

Either way the build bundles the file, with everything it imports, into one script, and TypeScript is compiled as in the rest of the app. `?worker&url` gives the bundle's URL for `new Worker(url, { type: "module" })`; `?worker&inline` is the same as `?worker`.

- **Module or classic.** `type: "module"`, and every `?worker` import, makes a module worker: top-level `await` works and `import.meta.url` is the worker's own URL. Without `type`, the worker is classic, and it can call `importScripts()`. Write `type` out in the `new Worker()` call, as a string in an object literal: the build reads it there to tell the two apart, and stops with the file and line when it cannot.
- **Types.** Messages are `unknown` until you say what they are. `DedicatedWorkerGlobalScope<Receive, Send>` at the top of a worker file types `self`, and `Worker<Send, Receive>` types the page's side, so `event.data` and `postMessage` are checked on both. `MessagePort`, `MessageChannel` and `BroadcastChannel` take message types the same way. The app's own globals, such as `window` and `document`, still type-check in a worker file; the [table below](#what-a-worker-has) lists what exists at run time.
- **Development.** Under `sk dev`, editing a worker file, or a file it imports, restarts the app.

A worker also starts from a `blob:` or a `data:` URL, which runs as written, without the build. With `type: "module"` its text is strict and can use top-level `await`, but not `import` or `export` statements: a worker that has one fails to load. A URL on the network is refused with a `SecurityError`.

## Messages

What `postMessage` sends is a structured clone: the receiver gets a copy. Plain objects, arrays, `Map`, `Set`, `Date`, typed arrays, `ImageData`, errors and the rest of what `structuredClone` takes can be sent. A `Blob` or a `File` goes by reference, without copying its bytes. A function, or an object holding one, throws a `DataCloneError`, and nothing is sent.

A copy costs time in proportion to its size, once on each side. For large binary data, transfer it instead: what is in the transfer list moves to the other side and is no longer usable here.

```ts
const pixels = new Uint8ClampedArray(width * height * 4);
worker.postMessage({ pixels: pixels.buffer, width, height }, [pixels.buffer]);
// pixels.buffer is detached now: its byteLength is 0
```

| Transferable  | What moves                                                                             |
| ------------- | -------------------------------------------------------------------------------------- |
| `ArrayBuffer` | The memory itself, without a copy. A WebAssembly memory's buffer cannot be transferred |
| `MessagePort` | The port, with the messages already queued for it                                      |
| `ImageBitmap` | The bitmap; the original can no longer be drawn or sent                                |

`postMessage(message, { transfer })` and `structuredClone(value, { transfer })` take the same list.

### MessageChannel

A `MessageChannel` is two entangled ports. It works on the page too, and a port can be transferred to a worker, so two workers can talk without going through the page:

```ts
const { port1, port2 } = new MessageChannel();
parser.postMessage({ to: "indexer" }, [port1]);
indexer.postMessage({ from: "parser" }, [port2]);
```

```ts
// In each worker
self.onmessage = (event) => {
  const port = event.ports[0];
  if (port) port.onmessage = (message) => handle(message.data);
};
```

A port holds its messages until `start()` is called or `onmessage` is set. `close()` disentangles it from its peer.

A [`BroadcastChannel`](/web-platform/broadcast-channel/) reaches the app's workers too: every open channel of the same name, on the page and in workers, gets the message. A worker from a `data:` URL has an opaque origin, so it does not hear the app's channels and cannot read the app's `blob:` URLs.

## What a worker has

A worker's global is a `DedicatedWorkerGlobalScope`, not a window:

| Group               | In a worker                                                                                                   |
| ------------------- | ------------------------------------------------------------------------------------------------------------- |
| The worker itself   | `self`, `name`, `location`, `navigator`, `postMessage()`, `close()`, `importScripts()` (classic workers only) |
| Events and errors   | `onmessage`, `onmessageerror`, `onerror`, `onunhandledrejection`, `reportError()`, events, `AbortController`  |
| Scheduling          | `setTimeout`, `setInterval`, `queueMicrotask`, `performance`                                                  |
| Messaging           | `structuredClone`, `MessageChannel`, `BroadcastChannel`, `Worker` (a worker can start its own)                |
| Network             | `fetch`, `Request`, `Response`, `Headers`, `FormData`, `XMLHttpRequest`, `EventSource`, `WebSocket`           |
| Data                | `URL`, `TextEncoder`, `TextDecoder`, `Blob`, `File`, `FileReader`, streams, compression streams, `crypto`     |
| Storage             | `indexedDB`                                                                                                   |
| Images and geometry | `ImageData`, `ImageBitmap`, `createImageBitmap`, `DOMMatrix`, `DOMPoint`, `DOMRect`                           |
| GPU                 | `navigator.gpu` and the WebGPU classes, without a canvas: see [WebGPU in a worker](#webgpu-in-a-worker)       |
| Output              | `console`                                                                                                     |

Not in a worker: `window`, `document` and the rest of the DOM, `requestAnimationFrame`, `localStorage` and `sessionStorage`, the clipboard, Web Audio, media devices, canvas and `OffscreenCanvas`, the `app*` objects, and native modules.

A worker's `console` lines appear in the app's log, with `[worker primes]` (its `name`, or a number) in front.

### WebGPU in a worker

A worker has `navigator.gpu`, with everything that needs no window: adapters and devices, error scopes, the `uncapturederror` event and `device.lost`, buffers and mapping, shader modules, compute and render pipelines, render passes to textures, render bundles and query sets. `copyExternalImageToTexture` takes an `ImageBitmap` or an `ImageData`, and throws a `TypeError` for any other source.

What needs the window is not there: `GPUCanvasContext`, since a worker has no canvas to present to, and `importExternalTexture`, `GPUExternalTexture` and `VideoFrame`.

`requestDevice()` in a worker always gets a device of its own on the page's adapter, with its own queue, validation, error scopes and loss. A buffer or a texture belongs to the device that made it, so the page and the worker cannot use each other's. What the GPU computed goes to the page in a message:

- **Numbers.** Read the buffer back, with `readBuffer()` of [`skathi:gpu`](/std/#skathigpu) or `mapAsync()`, and transfer the `ArrayBuffer`.
- **Pixels.** Read the texture with `readTexture()`, put the bytes in an `ImageData`, and send that, or an `ImageBitmap` made from it with `createImageBitmap()` and transferred.

When the worker ends, its device and everything made on it are released. [Compute in a worker](/guides/gpu-shaders/#compute-in-a-worker) runs an imported `.slang` shader this way.

### Skathi modules in a worker

A worker file imports [`skathi:` modules](/std/) as the page does, and `.toml` files too. The [module list](/std/) says which modules a worker has:

| In a worker                                                                                                                                                                        | Only on the page                                               |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| `skathi:binary`, `collections`, `encoding`, `ffi`, `fs`, `gpu`, `image`, `intrinsics`, `memory`, `network`, `numeric`, `os`, `process`, `runtime`, `text`, `time`, `toml`, `units` | `skathi:app`, `diagnostics`, `gamepad`, `hid`, `serial`, `usb` |

[`skathi:intrinsics`](/std/simd/) runs synchronously on the calling thread. For a large batch, transfer the input `ArrayBuffer` to a worker, process it in place there, then transfer it back. If you only need a total, the worker can [reduce the batch](/std/simd-kernel-f32/) with `Simd.kernelF32(x => x.abs().sum())` and post the resulting number. For double-precision data, recreate a `Float64Array` over the transferred buffer and use [`Simd.kernelF64`](/std/simd-kernel-f64/). Transfer the buffer back as well if the caller needs to reuse it.

In a worker, a promise settles in the worker that made the call, and an event goes to the worker that opened what fires it:

- [`skathi:sqlite`](/std/sqlite/) opens a separate connection in each worker. Send rows back with `postMessage` and set `busyTimeout` when several connections write the same file.
- `skathi:fs`: every call, the chunks of a stream and the changes a watch reports.
- `skathi:image`: decoding and encoding, which run on the same task threads as on the page.
- `skathi:process`: the output, the exit and the stdin writes of a child the worker started.
- `skathi:network`: `TcpSocket`, and the `change`, `online` and `offline` events of `network`, which every worker that imports it hears as the page does. `navigator.connection` is there too.
- `skathi:ffi`: a blocking call holds only the worker, and a `nonblocking` call settles there. A `NativeCallback` made in a worker runs in it. When a library calls it from a thread of its own, a `void` callback still runs in the worker; one that returns a value answers 0 there without running.
- `skathi:gpu`: `loadShader()` makes an imported `.slang` shader's module and layouts on the worker's own device, and structs, writers, `GpuTimer`, `readBuffer()` and `readTexture()` work as on the page. A worker file imports `.slang` files as the page does, and `sk build` packs their shader sets, blobs included.
- `skathi:text` and `skathi:runtime`: the `…Async` functions of `text` settle in the worker, and `gc` collects and measures the worker's own heap and hears `pressure` as the page does.

The `"permissions"` of sk.config.json apply in a worker as on the page: a worker reaches the same files, programs, libraries and hosts, and no more.

Importing a module of the second column, or a `native:` module, in a worker file stops the build with the module's name and the file that imports it. Work that needs them stays on the page, which can send the worker what it read.

A worker that reads a file and sends back what it found:

```ts
// src/log.worker.ts
import { fs } from "skathi:fs";

declare const self: DedicatedWorkerGlobalScope<string, { lines: number; errors: string[] }>;

self.onmessage = async (event) => {
  const text = await fs.readText(event.data);
  const lines = text.split("\n");
  self.postMessage({ lines: lines.length, errors: lines.filter((line) => line.includes("ERROR")) });
};
```

```ts
const worker = new Worker<string, { lines: number; errors: string[] }>(new URL("./log.worker.ts", import.meta.url), {
  type: "module",
});
worker.onmessage = (event) => console.log(`${event.data.errors.length} errors in ${event.data.lines} lines`);
worker.postMessage(logPath);
```

A worker can also use modules together:

```ts
// src/settings.worker.ts
import { TOML } from "skathi:toml";
import { TextDiff } from "skathi:text";

declare const self: DedicatedWorkerGlobalScope<{ before: string; after: string }, number>;

self.onmessage = async (event) => {
  const { before, after } = event.data;
  const changes = await TextDiff.changesAsync(TOML.stringify(TOML.parse(before)), after);
  self.postMessage(changes.length);
};
```

## Lifecycle and errors

- **A worker runs until it ends.** Dropping the last reference to the `Worker` object does not stop it: while its thread runs, it holds its memory.
- **`worker.terminate()`** stops it at once, even inside a loop that never yields. Nothing it sends afterwards arrives.
- **`self.close()`** ends it from inside, after the current task: its timers and the messages still queued are dropped.
- **Workers a worker started** end with it, and a reload of the app ends every worker.
- **What a worker opened closes with it.** Its file handles, streams, watches and sockets close, the programs it started are killed, and a call into one of its `NativeCallback`s returns 0 without running anything; those callbacks stop counting toward the 128 open ones once its `nonblocking` calls have returned. A promise it was waiting for is not settled.
- **At most 32 worker threads** run at once. A further `new Worker()` returns at once, and its worker starts when another one ends.

An error the worker does not handle goes first to the worker's own global: an exception to `self.onerror` and `error` listeners, a rejected promise to `unhandledrejection` listeners. Returning `true` from `onerror`, or `preventDefault()` in a listener, stops it there. Otherwise an exception reaches the `Worker` object as an `ErrorEvent` with `message`, `filename`, `lineno` and `colno`, and if no listener cancels it there either, it is reported as one of the app's own uncaught errors. A rejected promise does not fire `error` on the `Worker`: it is reported with the app's own unhandled rejections, with `[worker primes]` in front of its message.

A worker whose script does not load gets a plain `error` event, with no message.

```ts
worker.onerror = (event) => {
  if (event instanceof ErrorEvent) console.error(`${event.filename}:${event.lineno}: ${event.message}`);
  else console.error("the worker did not load");
  event.preventDefault();
};
```

## How it runs

Each worker is an operating-system thread with a JavaScript VM of its own, apart from the app's. The engine cannot run one VM on several threads, so a worker shares nothing with the page: its code is loaded into its own VM, and every message is copied from one heap to the other, except what is transferred. An [audio worklet](/guides/audio-worklets/#how-it-runs) runs the same way.

That has a price. Measured on a release build on Windows, starting a worker takes about 50 to 60 ms from `new Worker()` to its first message, and an idle worker holds about 18 MB. So:

- **Start a worker once and keep it.** Send it one job after another rather than starting one per job.
- **Use a few.** One worker per core the work can use is plenty; `navigator.hardwareConcurrency` tells how many there are.
- **Send less.** Transfer buffers, and send results rather than the state they came from.

A worker's loop is its own, and it is not throttled when the window is hidden or minimised.

## In an AOT build

With [`--aot`](/guides/aot/), each worker the build bundles is compiled into an image of its own, shipped in a file of its own beside the app's image, and runs from it on its thread. The file is named after the worker's: `primes.worker.ts` gives `primes.worker.image.dll` on Windows and `primes.worker.image.dylib` in the bundle's `Contents/Frameworks` on macOS. Two workers whose files have the same name, in different folders, stop the build until one is renamed.

A process that runs an image has no JIT, so a worker that is not in an image runs in the interpreter. That is the case for:

- a worker from a `blob:` or a `data:` URL, and the scripts `importScripts()` loads;
- a worker whose URL the build cannot see, such as a string; `sk check` reports it as [SK2011](/sk-check/sk2011/);
- every worker of a [`"publishSingleFile"`](/guides/aot/#one-file-publishsinglefile) build.

A worker's image that is missing or changed does not stop the app, as a missing `app.image.dll` or `app.image.dylib` does: that worker runs from its source, and the host log says why.

## Limits

- No `SharedWorker`. A `?sharedworker` import or a `new SharedWorker(new URL(…))` builds, and constructing it throws a `NotSupportedError`.
- No memory shared between threads: a `SharedArrayBuffer` cannot be sent to a worker, and there is no `Atomics.wait`.
- Streams cannot be transferred: read the chunks and send those.
- No `OffscreenCanvas` in a worker, and none can be transferred to one, so a worker's WebGPU renders to textures, not to a canvas.
- A worker's script is a file of the app, a `blob:` URL or a `data:` URL.
- A worker has only the [`skathi:` modules listed above](#skathi-modules-in-a-worker), and no `native:` modules.
- A `FileHandle`, a `TcpSocket`, a `Process`, a `NativeCallback` or a `NativeBuffer` stays in the thread that made it: send the bytes, in an `ArrayBuffer` you transfer.
