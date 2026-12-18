import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ConfigError, loadAppConfig } from "../cli/config";

const dirs: string[] = [];
afterAll(() => {
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
});

function app(effects: unknown): string {
  const root = mkdtempSync(join(tmpdir(), "sk-effects-config-"));
  dirs.push(root);
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src", "main.ts"), "console.log('hi');\n");
  writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "effects-test", version: "1.0.0", effects }));
  return root;
}

describe('"effects" in sk.config.json', () => {
  test('legacy "cache" booleans are ignored and "prewarm" is preserved', () => {
    expect(loadAppConfig(app({ cache: false })).raw.effects).toEqual({});
    expect(loadAppConfig(app({ prewarm: ["glass"], cache: true })).raw.effects).toEqual({ prewarm: ["glass"] });
    expect(() => loadAppConfig(app({ cache: "off" }))).toThrow(ConfigError);
    expect(() => loadAppConfig(app({ cache: 0 }))).toThrow(ConfigError);
  });

  test("an unknown key points to the supported setting", () => {
    expect(() => loadAppConfig(app({ cached: false }))).toThrow(/supported key is prewarm/);
  });
});
