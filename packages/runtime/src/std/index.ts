// The `skathi:<name>` modules by name, for the dev loader; a production bundle imports their files.

import * as app from "./app";
import * as binary from "./binary";
import * as collections from "./collections";
import * as diagnostics from "./diagnostics";
import * as encoding from "./encoding";
import * as ffi from "./ffi";
import * as fs from "./fs";
import * as gamepad from "./gamepad";
import * as gpu from "./gpu";
import * as hid from "./hid";
import * as image from "./image";
import * as intrinsics from "./intrinsics";
import * as isolator from "./isolator";
import * as memory from "./memory";
import * as network from "./network";
import * as numeric from "./numeric";
import * as os from "./os";
import * as power from "./power";
import * as process from "./process";
import * as runtime from "./runtime";
import * as serial from "./serial";
import * as sqlite from "./sqlite";
import * as text from "./text";
import * as time from "./time";
import * as toml from "./toml";
import * as units from "./units";
import * as usb from "./usb";

export const stdModules: Readonly<Record<string, Record<string, unknown>>> = {
  /** `app.quit()`, `app.restart()`, `app.getVersion()`, and the `app*` objects */
  app,
  /** Byte and bit readers and writers, byte order, LEB128, CRC-32 and CRC-64 */
  binary,
  /** `BitSet`, `BloomFilter`, `RingBuffer`, `DisjointSet`, `Trie`, `IntervalTree` */
  collections,
  /** Error reporting without a vendor: a durable outbox, host events, the device context, sessions and debug IDs */
  diagnostics,
  /** Hex, Base32, Base64, legacy text encodings and MIME types */
  encoding,
  /** `dlopen()` for C functions of the libraries the config allows, `struct()` and callbacks */
  ffi,
  /** `fs`, `dirs` and `Path` for files and folders by path, in the app's folders and what the config allows */
  fs,
  /** `gamepads` for controller snapshots, button and axis events, and rumble */
  gamepad,
  /** `wgsl` types, `struct()`, `GpuTimer`, `readTexture()`, `readBuffer()` for WebGPU */
  gpu,
  /** The USB HID devices the config allows: `hid.list()`, `connect` and `disconnect`, and `hid.open()` with input reports as events, output and feature reports */
  hid,
  /** `ImageDecoder`, `ImageEncoder`, `Image` for metadata, frame decoding and encoding off-thread */
  image,
  /** CPU features and SIMD operations on typed arrays and native buffers */
  intrinsics,
  /** Runs plugin modules in a separate VM with explicit module and host-function grants. */
  isolator,
  /** `NativeBuffer`, `Arena`, `MemoryView` for native memory without a copy, freed on demand */
  memory,
  /** Online, internet reachability, connection type, metered and roaming; `TcpSocket` to the hosts the config allows */
  network,
  /** Fixed-width integers and floats from `i8` to `u64`, plus `f16` and `f32` */
  numeric,
  /** Platform, architecture, OS release, host name, home and temp */
  os,
  /** Keep the system or display awake while a task runs */
  power,
  /** `Process.spawn()` and `Process.exec()` for the programs the config allows, without a shell */
  process,
  /** The Skathi version, the host's features, AOT and single-file, `gc` and `runtime.memoryUsage()` */
  runtime,
  /** The serial ports the config allows: `serial.list()`, `connect` and `disconnect`, and `serial.open()` with reads with timeouts, writes, streams, modem lines */
  serial,
  /** SQLite databases, prepared statements, transactions, encryption and backups */
  sqlite,
  /** `StringBuilder`, `StringReader`, `StringWriter`, `TextDiff`, `TextSearch`, `FuzzyMatcher`, `Glob` */
  text,
  /** `TimeSpan`, `Stopwatch`, `Deadline`, `Backoff`, `RetryPolicy`, `RateLimiter`, `TaskQueue`, `Timer`, `sleep()` */
  time,
  /** `TOML.parse()`, `TOML.stringify()`, and `import config from "./config.toml"` */
  toml,
  /** `DataSize`, `Frequency`, `Angle` */
  units,
  /** The USB devices the config allows: `usb.list()`, `connect` and `disconnect`, and `usb.open()` with interface claims, control, bulk and interrupt transfers */
  usb,
};
