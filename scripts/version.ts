import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";

interface Workspace {
  package: { version: string };
  dependencies: Record<string, string | { path?: string; version?: string }>;
}

export function rewriteCargo(text: string, version: string): string {
  const expected = Bun.TOML.parse(text) as { workspace: Workspace };
  expected.workspace.package.version = version;
  const local = new Set<string>();
  for (const [name, dep] of Object.entries(expected.workspace.dependencies)) {
    if (typeof dep !== "string" && dep.path && /^(crates|iot|vendor\/gpui\/crates)\//.test(dep.path)) {
      dep.version = dep.version?.startsWith("=") ? "=" + version : version;
      local.add(name);
    }
  }

  // Keep the TOML comments and layout, then check the result against the parsed manifest.
  let section = "";
  const result = text.replace(/^.+/gm, (line) => {
    const header = /^\s*\[([^\]]+)\]/.exec(line);
    if (header) section = header[1]!;
    const key = /^\s*([\w-]+)\s*=/.exec(line)?.[1];
    if (!key) return line;
    if (
      (section === "workspace.package" && key === "version") ||
      (section === "workspace.dependencies" && local.has(key))
    ) {
      return line.replace(/(\bversion\s*=\s*"=?)\d+\.\d+\.\d+"/, (_, prefix: string) => prefix + version + '"');
    }
    return line;
  });
  if (!isDeepStrictEqual(Bun.TOML.parse(result), expected)) {
    throw new Error("Cannot update Cargo.toml safely. Keep each workspace path and version on the same line.");
  }
  return result;
}

interface Package {
  name: string;
  version: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  optionalDependencies?: Record<string, string>;
}

export function rewritePackage(pkg: Package, names: Set<string>, version: string): void {
  for (const deps of [pkg.dependencies, pkg.devDependencies, pkg.peerDependencies, pkg.optionalDependencies]) {
    if (!deps) continue;
    for (const [name, spec] of Object.entries(deps)) {
      if (!names.has(name)) continue;
      const prefix = /^(?:workspace:)?[=~^]?/.exec(spec)![0];
      if (spec.slice(prefix.length) === pkg.version) deps[name] = prefix + version;
    }
  }
  pkg.version = version;
}

/** Moves the `skathi` dependency of the Cargo.toml samples in the docs. */
export function rewriteSamples(text: string, version: string): string {
  const minor = version.slice(0, version.lastIndexOf("."));
  return text.replace(/^(skathi = (?:\{ version = )?")\d+\.\d+"/gm, (_, prefix: string) => prefix + minor + '"');
}

function bump(version: string | undefined): void {
  if (!version || !/^(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}$/.test(version) || process.argv.length !== 3) {
    throw new Error("Usage: bun run version <x.y.z>");
  }
  const root = join(import.meta.dir, "..");
  const workspaces = [root, join(root, "tools/sk-aot")];
  const cargo = join(root, "Cargo.toml");
  const packages = [...new Bun.Glob("packages/*/package.json").scanSync({ cwd: root, absolute: true })].map((path) => ({
    path,
    pkg: JSON.parse(readFileSync(path, "utf8")) as Package,
  }));
  const names = new Set(packages.map(({ pkg }) => pkg.name));
  writeFileSync(cargo, rewriteCargo(readFileSync(cargo, "utf8"), version));
  for (const { path, pkg } of packages) {
    rewritePackage(pkg, names, version);
    writeFileSync(path, JSON.stringify(pkg, null, 2) + "\n");
  }
  const prebuilt = join(root, "crates/skathi-prebuilt/Cargo.toml");
  writeFileSync(prebuilt, readFileSync(prebuilt, "utf8").replace(/^version = ".+"$/m, `version = "${version}"`));
  const pages = new Bun.Glob("docs/pages/embedding/*.{md,mdx}").scanSync(root);
  for (const path of ["crates/skathi/README.md", ...pages]) {
    const file = join(root, path);
    writeFileSync(file, rewriteSamples(readFileSync(file, "utf8"), version));
  }
  for (const cwd of workspaces) execFileSync("cargo", ["update", "-w", "--offline"], { cwd, stdio: "inherit" });
  execFileSync("bun", ["install"], { cwd: root, stdio: "inherit" });
  for (const cwd of workspaces) {
    execFileSync("cargo", ["metadata", "--locked", "--offline", "--format-version", "1"], {
      cwd,
      stdio: ["ignore", "ignore", "inherit"],
    });
  }
}

if (import.meta.main) bump(process.argv[2]);
