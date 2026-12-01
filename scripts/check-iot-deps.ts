// Fails when a crate outside iot/ (the open crates, gpui, redjs, taffy) depends on a crate under iot/,
// which is under the Business Source License (iot/LICENSE).
//
//   bun scripts/check-iot-deps.ts

import { spawnSync } from "node:child_process";
import { join, relative, resolve, sep } from "node:path";

interface Dependency {
  name: string;
  path?: string;
}
interface Package {
  name: string;
  manifest_path: string;
  dependencies: Dependency[];
}

const ROOT = resolve(import.meta.dir, "..");
const IOT = join(ROOT, "iot") + sep;
const r = spawnSync("cargo", ["metadata", "--format-version", "1", "--locked"], {
  cwd: ROOT,
  encoding: "utf8",
  maxBuffer: 1 << 30,
});
if (r.status !== 0) throw new Error(`cargo metadata failed: ${r.stderr}`);
const packages = (JSON.parse(r.stdout) as { packages: Package[] }).packages;
const inIot = (path: string) => resolve(path).startsWith(IOT);
const iotNames = new Set(packages.filter((p) => inIot(p.manifest_path)).map((p) => p.name));
if (iotNames.size === 0) {
  console.error("cargo metadata lists no crate under iot/: is iot/host still a workspace member?");
  process.exit(1);
}
const wrong = packages
  .filter((p) => !inIot(p.manifest_path))
  .flatMap((p) =>
    p.dependencies
      .filter((d) => iotNames.has(d.name) || (d.path !== undefined && inIot(d.path)))
      .map((d) => `${relative(ROOT, p.manifest_path)} depends on ${d.name}`),
  );
if (wrong.length) {
  console.error(
    `${wrong.join("\n")}\nNothing outside iot/ may depend on it: move the shared part into an open crate instead.`,
  );
  process.exit(1);
}
console.log(`[iot] ${iotNames.size} crate(s) under iot/, none depended on from outside it`);
