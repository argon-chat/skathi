// SK_MINI_HOST=<mini-no-devtools> bun packages/test/specs/mini-publish.ts <new directory>
// Transfer that directory and run verify on a desktop of the same OS and architecture.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { create } from "../../cli/cli/create";
import { appendedPayloadOf } from "../../cli/cli/elf";
import { resolveMiniHost } from "../../cli/cli/host";
import { APP_SECTIONS, scriptSections } from "../../cli/cli/image-sections";
import { ICON_NAME, PAYLOAD_FILE } from "../../cli/cli/macos-bundle";
import { loadPayload } from "../../cli/cli/payload-info";
import { readFileRange, readPe, RT, shellIconCount, versionString } from "../../cli/cli/pe";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { PAYLOAD_NAME } from "../../cli/cli/stamp";
import { miniHost, miniPlatform, miniWorkDir, removeMiniWorkDir } from "./_mini-app";

const windows = miniPlatform === "windows";
const mac = miniPlatform === "macos";
const cli = resolve(import.meta.dir, "../../cli");
const fixtures = resolve(import.meta.dir, "../fixtures/mini");
const hash = (data: string | Uint8Array) => createHash("sha256").update(data).digest("hex");

function command(...cmd: string[]) {
  const result = Bun.spawnSync(cmd, { windowsHide: true });
  assert.equal(result.exitCode, 0, cmd.join(" ") + "\n" + result.stderr.toString() + result.stdout.toString());
  return result.stdout.toString().trim();
}

function project(dir: string, name: string, single: boolean) {
  if (name === "sequencer") {
    create(dir, { name, template: "sequencer", platforms: [miniPlatform], agents: "none" });
    const path = join(dir, "sk.config.json");
    const config: unknown = JSON.parse(readFileSync(path, "utf8"));
    assert(config && typeof config === "object");
    writeFileSync(path, JSON.stringify({ ...config, publishSingleFile: single }));
    return;
  }
  const framework = name === "invoice" ? "vue" : "svelte";
  const src = join(dir, "src");
  mkdirSync(src, { recursive: true });
  mkdirSync(join(dir, "assets"));
  writeFileSync(join(dir, "assets/token.txt"), name);
  copyFileSync(join(cli, "templates/icon.png"), join(dir, "icon.png"));
  copyFileSync(join(cli, "templates/config", framework, "vite.config.ts"), join(dir, "vite.config.ts"));
  for (const file of ["probe.ts", "App." + framework]) copyFileSync(join(fixtures, "published", file), join(src, file));
  for (const file of ["sum.worker.ts", "tone.worklet.ts"])
    copyFileSync(join(fixtures, "scripts/src", file), join(src, file));
  writeFileSync(
    join(src, "main.ts"),
    framework === "vue"
      ? 'import { createApp } from "vue"; import App from "./App.vue"; createApp(App).mount();'
      : 'import { mount } from "@skathi-native/runtime/svelte"; import App from "./App.svelte"; mount(App);',
  );
  writeFileSync(
    join(dir, "sk.config.json"),
    JSON.stringify({
      name: "skathi-mini-" + name,
      productName: "Mini " + name,
      version: "1.2.3",
      assets: ["assets"],
      publishSingleFile: single,
      windows: { icon: "icon.png" },
      macos: { bundleId: "org.skathi." + name },
    }),
  );
}

function inspect(dir: string, name: string, single: boolean) {
  const stock = name === "sequencer";
  const title = stock ? "Sequencer" : "Mini " + name;
  const root = mac ? join(dir, title + ".app/Contents") : dir;
  const exe = join(root, mac ? "MacOS" : "", title + (windows ? ".exe" : ""));
  const { payload, info } = loadPayload(exe);
  assert.equal(info.meta.name, stock ? name : "skathi-mini-" + name);
  assert.equal(info.meta.productName, title);
  assert.equal(info.meta.version, stock ? "0.1.0" : "1.2.3");
  assert.equal(info.meta.host?.variant, "mini-no-devtools");
  assert(
    info.aot &&
      !payload.entries.some((e) => e.kind === KIND.SCRIPT || e.kind === KIND.BYTECODE || e.name.startsWith("_vn/fs/")),
  );
  if (windows) {
    assert(shellIconCount(exe) > 0);
    assert.equal(versionString(exe, "ProductName"), title);
    assert.equal(versionString(exe, "ProductVersion"), info.meta.version);
  }
  if (mac) {
    command("codesign", "--verify", "--deep", "--strict", join(root, ".."));
    assert(readFileSync(join(root, "Resources", ICON_NAME + ".icns")).length > 8);
    assert.equal(
      command("plutil", "-extract", "CFBundleIdentifier", "raw", join(root, "Info.plist")),
      (stock ? "com.example." : "org.skathi.") + name,
    );
  }
  const ext = windows ? "dll" : mac ? "dylib" : "so";
  const libs = ["sum.worker.image.", "tone.worklet.image."].map((n) => n + ext);
  if (!mac)
    assert.deepEqual(
      readdirSync(dir).sort(),
      [title + (windows ? ".exe" : ""), ...(stock || single ? [] : libs)].sort(),
    );
  if (stock) {
    for (const effect of ["knob", "meter", "pad", "plate"])
      assert(
        payload.entries.some(
          (e) => e.kind === KIND.EFFECT && e.name.startsWith(NAMES.EFFECTS_DIR + effect + ".") && e.len,
        ),
      );
    return [];
  }
  assert.equal(Buffer.from(payload.bytes(payload.find(KIND.ASSET, "assets/token.txt")!)).toString(), name);
  const app = payload.find(KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST)!;
  const scripts = payload.find(KIND.NATIVE_MANIFEST, NAMES.SCRIPTS_NATIVE_MANIFEST)!;
  const text = Buffer.from(payload.bytes(app)).toString();
  assert(text.includes(hash(payload.bytes(scripts))));
  const base = mac
    ? 0
    : windows
      ? readPe(exe).resources.find((r) => r.type === RT.RCDATA && r.name === PAYLOAD_NAME)!.fileOffset
      : appendedPayloadOf(exe)!.offset;
  const file = mac ? "Resources/" + PAYLOAD_FILE : title + (windows ? ".exe" : "");
  const cases: string[] = [];
  function patch(label: string, offset: number, data: string, error: string) {
    assert(offset >= 0);
    cases.push([label, file, offset, data, error].join("\t"));
  }
  function omit(label: string, name: string, error: string) {
    // Keep offsets and the bank index valid while hiding one entry from the loader.
    const key = hash(name) + "/" + name;
    const index = Buffer.from(payload.index).indexOf(key);
    assert(index >= 0);
    const other = name.slice(0, -1) + "_";
    patch(label + "-missing", base + info.bytes - payload.index.length + index, hash(other) + "/" + other, error);
  }
  for (const entry of [app, scripts]) {
    const main = entry === app;
    const label = main ? "app" : "scripts";
    omit(label, entry.name, main ? "Missing native AOT manifest" : "Missing native script manifest");
    patch(
      label + "-corrupt",
      base + entry.start,
      "!",
      main ? "Invalid native AOT manifest" : "differs from the native script manifest",
    );
  }
  const field = '"imageSha256": "';
  assert(text.includes(field));
  patch("app-stale", base + app.start + text.indexOf(field) + field.length, "x", "imageSha256 differs");
  const scriptText = Buffer.from(payload.bytes(scripts)).toString();
  assert(scriptText.includes(field));
  patch(
    "scripts-stale",
    base + scripts.start + scriptText.indexOf(field) + field.length,
    "x",
    "differs from the native script manifest",
  );
  function image(label: string, section: string, key: string, error: string) {
    if (windows) {
      const header = Buffer.from(readFileRange(exe, 0, 4096));
      patch(label + "-missing", header.indexOf(section + "\0"), "!", "Missing native AOT image sections");
      patch(label, readPe(exe).sections.find((s) => s.name === section)!.raw, "!", error);
    } else {
      omit(label, key, "Missing embedded Mini");
      patch(label, base + payload.find(KIND.NATIVE_IMAGE, key)!.start, "!", error);
    }
  }
  if (!mac) image("app-image", APP_SECTIONS.header, NAMES.NATIVE_IMAGE, "imageSha256 differs");
  if (single)
    image(
      "script-image",
      scriptSections("0000").header,
      "sk/scripts/0000.image",
      "differs from the native script manifest",
    );
  return cases;
}

assert(miniHost && process.argv[2], "Set SK_MINI_HOST and supply a new destination directory");
const host = resolveMiniHost(miniHost);
assert.equal(host.info.variant, "mini-no-devtools");
const digest = hash(readFileSync(host.exe));
const dest = resolve(process.argv[2]);
mkdirSync(dest);
const work = miniWorkDir();
try {
  const revision = process.env.SK_BUILD_REVISION ?? command("git", "rev-parse", "HEAD");
  const plan = [revision + " " + miniPlatform + " " + process.arch + " host SHA256 " + digest];
  for (const layout of mac ? ["bundle"] : ["default", "single"]) {
    for (const name of ["sequencer", "invoice", "swatches"]) {
      const source = join(work, layout, name);
      project(source, name, layout === "single");
      for (const version of name === "sequencer" ? [1] : [1, 2]) {
        if (version === 2) {
          const path = join(source, "src/probe.ts");
          writeFileSync(path, readFileSync(path, "utf8").replace("const revision = 1", "const revision = 2"));
        }
        const id = [layout, name, version].join("-");
        console.log("Publishing", id);
        const out = join(work, id);
        command(
          process.execPath,
          join(cli, "cli/sk.ts"),
          "publish",
          source,
          "--aot",
          "--workload",
          host.exe,
          "--out",
          out,
        );
        assert.equal(hash(readFileSync(host.exe)), digest);
        const dir = join(dest, id);
        mkdirSync(dir);
        for (const file of readdirSync(out))
          if (file !== ".sk") cpSync(join(out, file), join(dir, file), { recursive: true });
        const cases = inspect(dir, name, layout === "single");
        if (name === "invoice" && version === 1) for (const entry of cases) plan.push(layout + "\t" + entry);
      }
    }
  }
  writeFileSync(join(work, "cases.txt"), plan.join("\n"));
  const driver = join(work, "mini-verify.rs");
  copyFileSync(join(import.meta.dir, "mini-verify.rs"), driver);
  const verifier = windows ? "verify.exe" : "verify";
  command(
    "rustc",
    "--edition=2024",
    ...(windows ? ["-C", "target-feature=+crt-static"] : []),
    driver,
    "-o",
    join(work, verifier),
  );
  copyFileSync(join(work, verifier), join(dest, verifier));
  console.log("Transfer", dest, "and run verify");
} finally {
  await removeMiniWorkDir(work);
}
