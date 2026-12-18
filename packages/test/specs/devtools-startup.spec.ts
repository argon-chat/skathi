import { expect, test } from "bun:test";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { launch } from "../src/index";
import { readHandshake, Wire } from "../src/wire";

const marks = ["processStart", "windowCreated", "codeReady", "connected", "treeReceived", "treePaint"] as const;
type Timing = Record<(typeof marks)[number], number>;

async function sample(): Promise<Timing> {
  const app = await launch({
    app: "packages/test/fixtures/devtools-on/src/main.ts",
    label: "devtools-startup",
    env: { SK_DEVTOOLS_RAISE: "off" },
  });
  let wire: Wire | undefined;
  try {
    await app.press("F12");
    const { inspectors }: { inspectors: { pid: number; window: number }[] } = await app.send("windows");
    const child = inspectors[0];
    if (!child) throw new Error(`F12 did not open an inspector. ${await app.tailLogs()}`);
    const slot = join(tmpdir(), "skathi", "devtools", `${app.pid}-w${child.window}`);
    let last: unknown;
    const deadline = Date.now() + 30_000;
    while (Date.now() < deadline) {
      await Bun.sleep(100);
      if (!wire) {
        try {
          const handshake = readHandshake(slot);
          if (handshake.pid !== child.pid) continue;
          wire = new Wire(handshake);
        } catch {
          continue;
        }
      }
      const { inspectorMs }: { inspectorMs?: Timing } = await wire.send("perf");
      last = inspectorMs;
      if (inspectorMs?.treePaint === undefined) continue;
      let previous = 0;
      for (const mark of marks) {
        expect(Number.isFinite(inspectorMs[mark])).toBe(true);
        expect(inspectorMs[mark]).toBeGreaterThanOrEqual(previous);
        previous = inspectorMs[mark];
      }
      expect(inspectorMs.processStart).toBeGreaterThan(0);
      return inspectorMs;
    }
    throw new Error(`Inspector ${child.pid} did not paint its tree. Last marks ${JSON.stringify(last)}`);
  } finally {
    wire?.close();
    await app.close();
  }
}

test(
  "F12 to the first paint of the inspector tree",
  async () => {
    const samples: Timing[] = [];
    for (let i = 0; i < 10; i++) samples.push(await sample());
    for (const mark of marks) {
      const times = samples.map((s) => s[mark]).sort((a, b) => a - b);
      const median = (times[4]! + times[5]!) / 2;
      console.log(`[devtools] ${mark} median ${median.toFixed(3)} ms over ${times.length} launches`);
    }
  },
  6 * 60_000,
);
