import { afterAll, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { loadAppConfig } from "../cli/config";
import { create } from "../cli/create";
import { devBundle } from "../cli/dev-bundle";

const root = mkdtempSync(join(tmpdir(), "sk-dev-bundle-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

test("the managed dev bundle carries the apphost dependencies and refreshes the edited assembly", () => {
  const app = join(root, "managed");
  create(app, { platforms: ["macos"] });
  const config = loadAppConfig(app);
  const dir = join(root, "host");
  mkdirSync(join(dir, "dev"), { recursive: true });
  const host = join(dir, "Counter");
  writeFileSync(host, "apphost");
  const files = [
    "Counter.dll",
    "Counter.deps.json",
    "Counter.runtimeconfig.json",
    "Skathi.Hosting.dll",
    "dev/libskathi_0.dylib",
  ];
  for (const file of files) writeFileSync(join(dir, file), file);
  const bundle = () => devBundle({ config, host, managed: true });
  const mac = join(bundle().app, "Contents/MacOS");
  for (const file of files) expect(readFileSync(join(mac, file), "utf8")).toBe(file);
  expect(bundle().changed).toBe(false);
  writeFileSync(join(dir, "Counter.dll"), "updated handler");
  expect(bundle().changed).toBe(true);
  expect(readFileSync(join(mac, "Counter.dll"), "utf8")).toBe("updated handler");
});

test("the dev app carries the usage descriptions under its own bundle id, and copies the host only when it changed", () => {
  const app = join(root, "my-app");
  create(app, { platforms: ["macos"] });
  const host = join(root, "sk-app");
  writeFileSync(host, "host v1");
  const config = loadAppConfig(app);

  const first = devBundle({ config, host });
  expect(first.changed).toBe(true);
  expect(first.exe).toBe(join(first.app, "Contents", "MacOS", "sk-app"));
  expect(readFileSync(first.exe, "utf8")).toBe("host v1");
  const plist = readFileSync(join(first.app, "Contents", "Info.plist"), "utf8");
  expect(plist).toContain("<key>NSMicrophoneUsageDescription</key>");
  expect(plist).toContain("<key>NSCameraUsageDescription</key>");
  expect(plist).toContain("<string>com.example.my-app.dev</string>");
  expect(plist).toContain("<key>CFBundleExecutable</key>\n\t<string>sk-app</string>");

  expect(devBundle({ config, host }).changed).toBe(false);

  writeFileSync(host, "host v2");
  utimesSync(host, new Date(), new Date(Date.now() + 5000));
  const rebuilt = devBundle({ config, host });
  expect(rebuilt.changed).toBe(true);
  expect(readFileSync(rebuilt.exe, "utf8")).toBe("host v2");
});
