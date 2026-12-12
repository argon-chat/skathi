import { afterAll, expect, test } from "bun:test";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  renameSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { loadAppConfig } from "../cli/config";
import { create } from "../cli/create";
import { devBundle } from "../cli/dev-bundle";
import { stageDotnetFiles } from "../cli/macos-bundle";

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
  writeFileSync(join(dir, "libskathi_0.dylib"), "production engine");
  const bundle = () => devBundle({ config, host, managed: true });
  const contents = join(bundle().app, "Contents");
  const mac = join(contents, "MacOS");
  for (const file of files) {
    expect(lstatSync(join(mac, file)).isSymbolicLink()).toBe(true);
    expect(readFileSync(join(mac, file), "utf8")).toBe(file);
    expect(readFileSync(join(contents, "Resources", file), "utf8")).toBe(file);
  }
  expect(readFileSync(join(contents, "Frameworks/libskathi_0.dylib"), "utf8")).toBe("dev/libskathi_0.dylib");
  expect(bundle().changed).toBe(false);
  writeFileSync(join(dir, "Counter.dll"), "updated handler");
  expect(bundle().changed).toBe(true);
  expect(readFileSync(join(mac, "Counter.dll"), "utf8")).toBe("updated handler");
  rmSync(join(mac, "Counter.dll"));
  writeFileSync(join(mac, "Counter.dll"), "misplaced assembly");
  expect(bundle().changed).toBe(true);
  expect(readFileSync(join(mac, "Counter.dll"), "utf8")).toBe("updated handler");
  expect(bundle().changed).toBe(false);
});

for (const mode of ["jit", "aot"]) {
  test(`a relocated ${mode} bundle keeps managed data out of the signed code directories`, () => {
    const source = join(root, mode);
    const app = join(root, mode + ".app");
    const contents = join(app, "Contents");
    mkdirSync(source);
    const files = ["app.skpk", "assets.skpk"];
    if (mode === "jit")
      files.push("Counter.dll", "Counter.deps.json", "Counter.runtimeconfig.json", "Microsoft.Extensions.Logging.dll");
    const engine = "libskathi_0.dylib";
    for (const name of [...files, engine, "Counter.pdb", "Counter.skathi.json"])
      writeFileSync(join(source, name), name);
    stageDotnetFiles({ source, contents, dev: false });
    const moved = join(root, mode + "-moved.app");
    renameSync(app, moved);
    const mac = join(moved, "Contents/MacOS");
    const resources = join(moved, "Contents/Resources");
    for (const name of files) {
      expect(readlinkSync(join(mac, name))).toBe(join("..", "Resources", name));
      expect(readFileSync(join(mac, name), "utf8")).toBe(name);
      expect(lstatSync(join(resources, name)).isFile()).toBe(true);
    }
    for (const dir of [mac, resources]) expect(readFileSync(join(dir, engine), "utf8")).toBe(engine);
    expect(lstatSync(join(moved, "Contents/Frameworks", engine)).isFile()).toBe(true);
    expect(existsSync(join(mac, "Counter.pdb"))).toBe(false);
    expect(existsSync(join(mac, "Counter.skathi.json"))).toBe(false);
  });
}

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
