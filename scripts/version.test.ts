import { expect, test } from "bun:test";
import { rewriteCargo, rewritePackage } from "./version";

test("only the workspace and its path dependencies follow the release", () => {
  const manifest = `[workspace.package]
version = "0.14.1"

[workspace.dependencies]
sk-tree = { path = "crates/sk-tree", version = "0.14.1", default-features = false }
gpui = { package = "skathi-gpui", path = "vendor/gpui/crates/gpui", version = "0.14.1" }
sk-render-shaders = { version = "=0.14.1", path = "crates/sk-render-shaders" }
sk-iot-crypto = { path = "iot/crypto", version = "0.14.1" }
p521 = { version = "0.14.1" }
redjs = { path = "vendor/redjs/redjs", version = "0.14.1" }
taffy = { package = "skathi-taffy", version = "=0.14.1" }

[package]
version = "0.14.1"
`;
  const result = rewriteCargo(manifest, "0.15.0");
  const external = manifest.indexOf("p521");
  expect(result).toBe(manifest.slice(0, external).replaceAll("0.14.1", "0.15.0") + manifest.slice(external));
});

test("a missing local version fails before writing a partial bump", () => {
  const manifest = `[workspace.package]
version = "1.0.0"
[workspace.dependencies]
sk-tree = { path = "crates/sk-tree" }
`;
  expect(() => rewriteCargo(manifest, "1.1.0")).toThrow("Cannot update Cargo.toml safely");
});

test("only local npm dependencies on the old version move", () => {
  const pkg = {
    name: "cli",
    version: "1.2.3",
    dependencies: { runtime: "1.2.3", external: "1.2.3" },
    devDependencies: { runtime: "workspace:*" },
    peerDependencies: { runtime: "^1.2.3", cli: "1.0.0" },
    optionalDependencies: { runtime: "workspace:~1.2.3" },
  };
  rewritePackage(pkg, new Set(["runtime", "cli"]), "1.3.0");
  expect(pkg.version).toBe("1.3.0");
  expect(pkg.dependencies).toEqual({ runtime: "1.3.0", external: "1.2.3" });
  expect(pkg.devDependencies).toEqual({ runtime: "workspace:*" });
  expect(pkg.peerDependencies).toEqual({ runtime: "^1.3.0", cli: "1.0.0" });
  expect(pkg.optionalDependencies).toEqual({ runtime: "workspace:~1.3.0" });
});
