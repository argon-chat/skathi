import { app } from "./app";
import { binary } from "./binary";
import { collections } from "./collections";
import { diagnostics } from "./diagnostics";
import { encoding } from "./encoding";
import { ffi } from "./ffi";
import { fs } from "./fs";
import { gpu } from "./gpu";
import { gamepad } from "./gamepad";
import { hid } from "./hid";
import { image } from "./image";
import { intrinsics } from "./intrinsics";
import { isolator } from "./isolator";
import { memory } from "./memory";
import { network } from "./network";
import { numeric } from "./numeric";
import { os } from "./os";
import { power } from "./power";
import { process } from "./process";
import { runtime } from "./runtime";
import { sqlite } from "./sqlite";
import { serial } from "./serial";
import { text } from "./text";
import { categories, type Category, type Module, type StdEntry } from "./shared";
import { time } from "./time";
import { toml } from "./toml";
import { units } from "./units";
import { usb } from "./usb";

export { categories };
export type { Category, StdEntry };

export const categoryNotes: Readonly<Partial<Record<Category, string>>> = {
  "skathi:isolator":
    "Experimental. Run code apart from the app, in a realm, a VM or a process of its own, with only the access you grant. See [Isolates](/guides/isolates/) for levels, grants, messages and limits.",
  "skathi:app":
    "Ending and restarting the app and reading its version, and the `app*` objects for the desktop around it: windows, tray, hotkeys, storage, the shell and the rest. Their rows open their pages in the [App API](/app-api/) and [Window API](/window-api/) references.",
  "skathi:runtime":
    "The Skathi the app runs on: its version, the features the host was built with, and whether the code was compiled ahead of time or packed into a single file. The JS heap: its size, collections on demand, and an event when the system runs low on memory.",
  "skathi:diagnostics":
    "What an error reporter needs from the host, with no vendor in it: an outbox on disk that sends from a host thread and survives going offline and closing, events for console lines, requests, windows and the outbox's answers, the device and app context, how the last launch ended, and the debug IDs that match stack frames to the source maps `sk publish` writes. [`@skathi-native/sentry`](/guides/sentry/) is built on it.",
  "skathi:os":
    "The machine: platform, architecture, OS release, host name, and the home and temp folders. Every value is read once and does not change while the app runs.",
  "skathi:power": "Prevent idle sleep during work that can continue with the window hidden.",
  "skathi:network":
    "Whether there is a connection, whether it reaches the internet, what kind it is, and whether it is metered or roaming, with an event when any of that changes. TCP connections as web streams, to the hosts and ports sk.config.json allows under `permissions.network`.",
  "skathi:numeric":
    "Fixed-width integers and floats with the arithmetic of the width: wrapping, checked and saturating operations, bit operations and exact conversions.",
  "skathi:intrinsics":
    "Apply a single operation to a typed array or native buffer, or combine operations in a reusable [F32](/std/simd-kernel-f32/), [F64](/std/simd-kernel-f64/) or [I32](/std/simd-kernel-i32/) kernel. [Simd](/std/simd/) chooses the implementation for the processor. You can also check [CPU features](/std/cpu/) and select an instruction set yourself. The [SIMD guide](/guides/simd/) shows when a batch beats a JavaScript loop.",
  "skathi:toml": "TOML 1.1 to JS values and back, and `.toml` imports.",
  "skathi:binary":
    "Reading and writing binary formats: byte and bit cursors over a buffer, byte order, LEB128 integers, and CRC-32 and CRC-64 checksums.",
  "skathi:encoding":
    "Bytes to text and back: hex, Base32, Base64, the legacy text encodings `TextDecoder` knows and can also encode here, and MIME types by extension or content.",
  "skathi:ffi":
    "C functions of a library the app ships or the system has, called from JS without a Rust build. Only the libraries sk.config.json lists under `permissions.ffi` load. A fault in the library ends the app; for your own native code, write a [native module](/embedding/native-modules/).",
  "skathi:process":
    "Programs started from JS without a shell: their output and input as streams, their exit code, and a run-to-the-end form that answers with the output as text. Only the programs sk.config.json lists under `permissions.process` start, with the arguments the list allows.",
  "skathi:fs":
    "Files and folders by path, on worker threads: read and write whole files, list, copy, move and remove, the app's own folders, and path strings by the platform's rules. The app's folders need no permission; any other path must be under an entry of `permissions.fs`.",
  "skathi:sqlite":
    "SQLite files and memory databases with prepared statements, transactions, user-defined functions, encrypted storage and online backups.",
  "skathi:serial":
    "Serial ports opened for this app alone: speed and framing, reads with a timeout, a pause that ends a frame or an exact length, writes with a timeout, web streams, and the modem lines. The ports there are, and events as they come and go. Only the ports sk.config.json allows under `permissions.serial`, by name or by USB device, are shown or open, and only ports with a device behind them.",
  "skathi:hid":
    "USB HID devices that are not keyboards or mice: input reports as events, output and feature reports with timeouts, the devices there are, and events as they come and go. Only the devices sk.config.json allows under `permissions.hid` are shown or open, and only the collections its rules name; security keys, keyboards, pointers and touch screens never are.",
  "skathi:usb":
    "USB devices with no driver of their own, as a board running your firmware is: claim an interface, then control, bulk and interrupt transfers with timeouts and an `AbortSignal`, the devices there are, and events as they come and go. Only the devices sk.config.json allows under `permissions.usb` are shown or open; interfaces of classes with a module or permission of their own (cdc, hid, mass storage and the rest) stay closed unless a rule names the class, and hubs and security keys never open.",
  "skathi:memory":
    "Native memory JS reads and writes without a copy and frees when it says so: buffers the host allocates, an arena that frees a frame's buffers at once, and strided views over them. FFI, `skathi:binary` and `skathi:gpu` take the buffers as they are.",
  "skathi:image":
    "Read image dimensions and orientation, decode still images and animated frames, and encode images on worker threads. JS can read the decoded pixels directly in native memory.",
  "skathi:gpu":
    "WGSL structs described once: the layout of a uniform, storage or vertex buffer, the declaration for the shader, and a writer that puts values at the right offsets; and two things every WebGPU app writes again, GPU pass timing and reading a texture or a buffer back. It goes with [WebGPU](/web-platform/webgpu/).",
  "skathi:text":
    "Build and read strings, compute differences and three-way merges, apply git patches, search for many words at once, rank labels with fuzzy matching, and match paths with globs.",
  "skathi:time":
    "Durations as values, measuring elapsed time, a pause that can be cancelled, deadlines that travel with a call, retry delays, rate limiting, bounded task queues and a timer that does not drift.",
  "skathi:units":
    "Quantities that carry their unit: sizes of data, frequencies and angles, with parsing, conversion and formatting.",
  "skathi:collections":
    "Data structures that JS does not have and that are slow to write in it: bit sets, Bloom filters, ring buffers, disjoint sets, tries and interval trees.",
};

export const entries: readonly StdEntry[] = [
  ...app,
  ...gamepad,
  ...runtime,
  ...diagnostics,
  ...os,
  ...power,
  ...network,
  ...numeric,
  ...intrinsics,
  ...toml,
  ...binary,
  ...encoding,
  ...ffi,
  ...process,
  ...fs,
  ...sqlite,
  ...serial,
  ...hid,
  ...usb,
  ...memory,
  ...image,
  ...isolator,
  ...gpu,
  ...text,
  ...time,
  ...units,
  ...collections,
];

/** Each module, by whether a worker can import it. */
export const workerSupport: ReadonlyMap<Category, Module> = new Map(
  entries.map((entry) => [entry.category, entry.worker]),
);
