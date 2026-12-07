import { CRC32 } from "skathi:binary";
import { BitSet } from "skathi:collections";
import { Base64 } from "skathi:encoding";
import { NativeBuffer } from "skathi:memory";
import { u8 } from "skathi:numeric";
import { os } from "skathi:os";
import { gc, Runtime, runtime } from "skathi:runtime";
import { TextDiff } from "skathi:text";
import { TimeSpan } from "skathi:time";
import { TOML } from "skathi:toml";
import { DataSize } from "skathi:units";
import type { Failed, Report } from "./report";
import settings from "./settings.toml";

declare const self: DedicatedWorkerGlobalScope<null, Report | Failed>;

self.onmessage = () => {
  report().then(
    (made) => self.postMessage(made),
    (error: unknown) => self.postMessage({ failed: String(error) }),
  );
};

async function report(): Promise<Report> {
  const buffer = NativeBuffer.alloc(4);
  const size = buffer.byteLength;
  buffer.free();
  const changes = await TextDiff.changesAsync("a\nb\nc\n", "a\nB\nc\n");
  const collections = gc.stats().collections.full.count;
  gc.collect({ release: false });
  return {
    binary: CRC32.compute(new TextEncoder().encode("123456789")),
    collections: new BitSet(8).set(3).set(5).count(),
    encoding: Base64.encode(new Uint8Array([1, 2, 3])),
    memory: size,
    numeric: u8.saturating(300),
    os: typeof os.platform === "string" && os.platform.length > 0,
    runtime: typeof runtime.version === "string" && typeof Runtime.isAot() === "boolean",
    gc: gc.stats().collections.full.count > collections,
    text: changes.map((c) => c.oldStart),
    time: TimeSpan.fromSeconds(2).totalMilliseconds,
    toml: Number(TOML.parse("n = 7").n),
    units: DataSize.bytes(1536).to("KiB"),
    settings: String(settings.title),
  };
}
