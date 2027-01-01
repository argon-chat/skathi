// bun benches/aot/audio/build.ts
import { strict as assert } from "node:assert";
import {
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dir, "../../..");
const target = "x86_64-pc-windows-msvc";
const cache = join(root, ".sk-test-artifacts");
const build = join(root, "target/audio-bench");
const release = join(build, target, "release");
assert(process.platform === "win32" && process.arch === "x64", "The WASAPI probe needs Windows x64");

function cargo(args: string[], capture = false) {
  const result = Bun.spawnSync(["cargo", ...args], {
    cwd: root,
    stdout: capture ? "pipe" : "inherit",
    stderr: "inherit",
  });
  if (!result.success) throw Error(`cargo ${args.join(" ")} failed`);
  return result.stdout?.toString();
}

function inject(file: string, changes: [string, string][]) {
  let text = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
  for (const [anchor, replacement] of changes) {
    assert.equal(text.split(anchor).length, 2, `Update the probe for ${file} at ${anchor}`);
    text = text.replace(anchor, replacement);
  }
  writeFileSync(file, text);
}

mkdirSync(cache, { recursive: true });
export const out = mkdtempSync(join(cache, "audio-hosts-"));
const cpal = join(out, "cpal");
// Keep the runtime two levels below the workspace for its relative dependencies.
const mini = mkdtempSync(join(cache, "audio-mini-"));
try {
  const metadata: { packages: { name: string; manifest_path: string }[] } = JSON.parse(
    cargo(["metadata", "--locked", "--format-version", "1", "--filter-platform", target], true)!,
  );
  const packages = metadata.packages.filter((p) => p.name === "cpal");
  assert.equal(packages.length, 1);
  cpSync(dirname(packages[0]!.manifest_path), cpal, { recursive: true });
  cpSync(join(root, "crates/sk-mini-runtime"), mini, { recursive: true });
  const wasapi = join(cpal, "src/host/wasapi");
  copyFileSync(join(import.meta.dir, "wasapi.rs"), join(wasapi, "probe.rs"));
  inject(join(wasapi, "device.rs"), [
    [
      "let client_flow = AudioClientFlow::Render",
      `std::fs::write(std::env::var_os("SK_BENCH_DEVICE").unwrap(), self.description()?.name()).unwrap();
            let client_flow = AudioClientFlow::Render`,
    ],
  ]);
  inject(join(wasapi, "stream.rs"), [
    ["fn run_output(", '#[path = "probe.rs"] mod probe;\nfn run_output('],
    ["let mut frames_written: u64 = 0;", "let mut frames_written: u64 = 0; let mut probe = probe::Probe::new();"],
    ["&mut frames_written,", "&mut frames_written, &mut probe,"],
    ["frames_written: &mut u64,", "frames_written: &mut u64, probe: &mut probe::Probe,"],
    ["data_callback(&mut data, &info);", "probe.render(data_callback, &mut data, &info, frames_available);"],
    ["\n}\n\n/// Attempts to elevate", "\n    probe.finish(&run_ctxt.stream);\n}\n\n/// Attempts to elevate"],
  ]);
  copyFileSync(join(import.meta.dir, "pauses.rs"), join(mini, "src/engine/gc/pauses.rs"));
  inject(join(mini, "src/engine/gc.rs"), [
    ["mod cleanup;", "mod cleanup; mod pauses;"],
    ["struct Collector {", "struct Collector { trace: pauses::Pauses,"],
    ["self.gc.pauses += 1;", "self.gc.record_pause(elapsed); self.gc.pauses += 1;"],
  ]);
  // The standalone host exits without dropping its VM. Flush on the app's post-run stats query.
  inject(join(mini, "src/engine/bridge/lifetime.rs"), [
    [
      "*out = unsafe { vm(g) }.bridge.weak.stats;",
      "let vm = unsafe { vm(g) }; vm.gc.flush_pauses(); *out = vm.bridge.weak.stats;",
    ],
  ]);

  const paths = "paths=" + JSON.stringify([cpal, mini]);
  const args = ["build", "--release", "--target", target, "--target-dir", build];
  for (const engine of ["mini", "prod"]) {
    cargo([
      ...args,
      "--locked",
      "--config",
      paths,
      "-p",
      "sk-app",
      "--no-default-features",
      "--features",
      `full,icu-root,${engine}`,
    ]);
    copyFileSync(join(release, "sk-app.exe"), join(out, engine === "mini" ? "mini.exe" : "jsc.exe"));
  }
  cargo([...args, "--manifest-path", "crates/sk-image/Cargo.toml"]);
  for (const file of ["skimage.dll", ...readdirSync(release).filter((f) => /^icudt\d+l\.dat$/.test(f))]) {
    copyFileSync(join(release, file), join(out, file));
  }
  if (import.meta.main) console.log(`bun benches/aot/audio.ts --hosts "${out}"`);
} finally {
  rmSync(cpal, { recursive: true, force: true });
  rmSync(mini, { recursive: true, force: true });
}
