import type { SkApp } from "../src/index";

// The devtools memory report ignores the GC request on Linux.
export async function collectGarbage(app: SkApp): Promise<void> {
  const collected: unknown = await app.eval(`(() => {
    const { gc } = __sk_std;
    const before = gc.stats().collections.full.count;
    gc.collect();
    return gc.stats().collections.full.count > before;
  })()`);
  if (collected !== true) throw new Error("The app did not run a full garbage collection");
}
