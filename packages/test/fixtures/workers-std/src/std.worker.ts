import { CRC32 } from "skathi:binary";
import { BitSet } from "skathi:collections";
import { Base64 } from "skathi:encoding";
import { Avx, Cpu, Simd } from "skathi:intrinsics";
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
  const data = Float32Array.of(3);
  const kernel = Simd.kernelF32((x, y, z) => x.mul(y).add(z));
  kernel.run(buffer, data, data, data);
  const ops = Avx.isSupported ? Avx : Simd;
  if (Cpu.supports("avx") !== Avx.isSupported) throw new Error("AVX detection disagrees");
  ops.addF32(buffer, buffer, data);
  const intrinsics = Simd.sumF32(buffer);
  buffer.free();
  const lengths = new Float32Array(35).fill(3);
  const magnitude = Simd.kernelF32((x, y) => {
    const squared = x.mul(x).add(y.mul(y));
    return squared.sqrt();
  });
  magnitude.run(lengths, lengths, new Float32Array(lengths.length).fill(4));
  if (!lengths.every((v) => v === 5)) throw new Error("kernelF32 failed on a vector or tail");
  const scaled = Simd.kernelF32((x, y, z) => x.sub(y).abs().div(z).sqrt());
  scaled.run(lengths, lengths, new Float32Array(35).fill(13), new Float32Array(35).fill(2));
  if (!lengths.every((v) => v === 2)) throw new Error("kernelF32 failed in place");
  const signed = Simd.kernelI32((x, y) => x.lessThan(y).select(x.mul(y), x.sub(y)));
  const integers = new Int32Array(35).fill(-2147483648);
  integers[0] = 2147483647;
  signed.run(integers, integers, new Int32Array(35).fill(2));
  if (!integers.every((v, i) => v === (i === 0 ? 2147483645 : 0))) throw new Error("kernelI32 failed in a worker");
  const distance = Simd.kernelF32((x, y) => x.sub(y).abs().sum());
  const squares = Simd.kernelI32((x) => x.dot(x));
  if (distance.run(lengths, new Float32Array(35).fill(5)) !== 105 || squares.run(integers) !== 9)
    throw new Error("SIMD reduction failed in a worker");
  if (distance.run(lengths, 5) !== 105) throw new Error("SIMD scalar input failed in a worker");
  const adjust = Simd.kernelF32((x, gain) => x.mul(gain).add(0.5));
  adjust.run(lengths, lengths, -2);
  if (!lengths.every((v) => v === -3.5)) throw new Error("SIMD scalar broadcast failed in a worker");
  if (typeof Simd.kernelF64 === "function") {
    const input = new Float64Array(35).fill(16777217);
    const normalize = Simd.kernelF64((x, center) => x.sub(center).div(2));
    const energy = Simd.kernelF64((x) => x.sub(0.25).dot(x));
    normalize.run(input, input, 16777216);
    if (energy.run(input) !== 4.375) throw new Error("SIMD double precision failed in a worker");
  }
  const changes = await TextDiff.changesAsync("a\nb\nc\n", "a\nB\nc\n");
  const collections = gc.stats().collections.full.count;
  gc.collect({ release: false });
  return {
    binary: CRC32.compute(new TextEncoder().encode("123456789")),
    collections: new BitSet(8).set(3).set(5).count(),
    encoding: Base64.encode(new Uint8Array([1, 2, 3])),
    intrinsics,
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
