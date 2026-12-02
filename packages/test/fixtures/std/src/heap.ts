import { gc, runtime } from "skathi:runtime";

const attempt = (run: () => unknown): string => {
  try {
    run();
    return "ok";
  } catch (e) {
    return (e as Error).name;
  }
};

function allocate(): number {
  const junk: { i: number; s: string }[] = [];
  for (let i = 0; i < 300_000; i++) junk.push({ i, s: `item ${i}` });
  gc.collect({ mode: "young" });
  const size = gc.stats().heapSize;
  return junk.length > 0 ? size : 0;
}

export function heap() {
  gc.collect();
  const before = gc.stats();
  const grown = allocate();
  const fullMs = gc.collect();
  const after = gc.stats();
  const youngMs = gc.collect({ mode: "young" });
  const afterYoung = gc.stats();
  const buffer = new ArrayBuffer(8 << 20);
  const usage = runtime.memoryUsage();
  const memory = performance.memory;
  return {
    taken: [fullMs, youngMs].every((ms) => Number.isFinite(ms) && ms >= 0),
    grew: grown > before.heapSize + 5_000_000,
    shrank: after.heapSize < grown - 5_000_000,
    counted: [
      after.collections.full.count >= before.collections.full.count + 2,
      afterYoung.collections.young.count > after.collections.young.count,
      afterYoung.collections.count === afterYoung.collections.young.count + afterYoung.collections.full.count,
      afterYoung.collections.totalMs > before.collections.totalMs,
    ],
    usage: [
      usage.rss > usage.heapUsed,
      usage.heapUsed > 0 && usage.heapTotal >= usage.heapUsed,
      usage.arrayBuffers >= buffer.byteLength && usage.external >= usage.arrayBuffers,
    ],
    memory: [
      memory.usedJSHeapSize > 0,
      memory.totalJSHeapSize >= memory.usedJSHeapSize,
      memory.jsHeapSizeLimit >= memory.totalJSHeapSize,
    ],
    refused: [
      attempt(() => gc.collect({ mode: "young", release: true })),
      attempt(() => gc.collect({ release: false, code: true })),
      attempt(() => gc.collect({ mode: "old" as "full" })),
      attempt(() =>
        gc.collect({
          get release(): boolean {
            throw new SyntaxError("from a getter");
          },
        }),
      ),
    ],
    target: gc instanceof EventTarget,
  };
}
