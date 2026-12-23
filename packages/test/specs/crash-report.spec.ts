import { expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { parseReport } from "../../cli/cli/symbolicate";
import { launch } from "../src/index";

function running(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

test("a fault in a library called from JavaScript leaves a report with the stack through the engine", async () => {
  const data = mkdtempSync(join(tmpdir(), "sk-crash-report-"));
  const app = await launch({ app: "packages/test/fixtures/crash", label: "crash-report", env: { SK_DATA_DIR: data } });
  try {
    await app.eval("__crash()");
    const deadline = Date.now() + 20_000;
    while (running(app.pid) && Date.now() < deadline) await Bun.sleep(25);
    expect(running(app.pid)).toBe(false);

    const path = join(data, "crashes", "crash-1.txt");
    expect(existsSync(path)).toBe(true);
    const text = readFileSync(path, "utf8");
    const report = parseReport(text);
    expect(report.head).toContain("App: sk-test-crash");
    // The library, the host's call into it, the engine, and the event loop below.
    const modules = report.frames.map((f) => f.module);
    const host = modules.filter((m) => m !== null && /^sk-/.test(m));
    expect(modules[0]).not.toMatch(/^sk-/);
    expect(host.length).toBeGreaterThan(8);
    expect(report.modules.has(host[0]!)).toBe(true);
    expect(text).not.toContain(basename(data));
  } finally {
    await app.close();
    await rm(data, { recursive: true, force: true });
  }
}, 60_000);
