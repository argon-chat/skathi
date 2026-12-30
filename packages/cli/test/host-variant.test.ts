import { afterAll, describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { appMeta, modeVariant } from "../cli/build-app";
import {
  ConfigError,
  ENGINE_FEATURES,
  loadAppConfig,
  parseVariant,
  SHADER_MODELS,
  platformVariants,
  cargoFeatureArgs,
} from "../cli/config";
import { checkHost, CLI_VERSION, type HostInfo, type ResolvedHost } from "../cli/host";

const roots: string[] = [];
afterAll(() => roots.forEach((r) => rmSync(r, { recursive: true, force: true })));

function app(body: Record<string, unknown>): string {
  const root = mkdtempSync(join(tmpdir(), "sk-variant-"));
  roots.push(root);
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src", "main.ts"), "");
  writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "t", version: "1.0.0", ...body }));
  return root;
}

describe("variant names", () => {
  test("accepts the production workloads", () => {
    expect(parseVariant("mini", "t")).toBe("mini");
    expect(parseVariant("mini-no-devtools", "t")).toBe("mini-no-devtools");
    expect(() => parseVariant("aot-nojit", "t")).toThrow(ConfigError);
    expect(() => parseVariant("aot-nojit-devtools", "t")).toThrow(ConfigError);
    expect(platformVariants("windows", "x64")).toEqual(["standard", "no-devtools", "mini", "mini-no-devtools"]);
    expect(platformVariants("windows", "arm64")).toEqual(["standard", "no-devtools"]);
    expect(platformVariants("macos", "arm64")).toEqual(["standard", "no-devtools", "mini", "mini-no-devtools"]);
    expect(platformVariants("macos", "x64")).toEqual(["standard", "no-devtools"]);
    expect(platformVariants("linux", "x64")).toEqual(["standard", "no-devtools", "mini", "mini-no-devtools"]);
    expect(platformVariants("linux", "arm64")).toEqual(["standard", "no-devtools"]);
    expect(cargoFeatureArgs("mini")).toEqual(["--no-default-features", "--features", "full,mini"]);
    expect(cargoFeatureArgs("mini-no-devtools")).toEqual([
      "--no-default-features",
      "--features",
      "full,mini,no-devtools",
    ]);
    expect(parseVariant("standard", "t")).toBe("standard");
    expect(parseVariant(" no-devtools ", "t")).toBe("no-devtools");
    expect(() => parseVariant("no-audio", "t")).toThrow(ConfigError);
    expect(() => parseVariant("no-devtools+no-audio", "t")).toThrow(ConfigError);
  });
});

describe("sk.config.json", () => {
  test('"publishDevtools" is a boolean, off by default', () => {
    expect(loadAppConfig(app({})).publishDevtools).toBe(false);
    expect(loadAppConfig(app({ publishDevtools: true })).publishDevtools).toBe(true);
    expect(() => loadAppConfig(app({ publishDevtools: "yes" }))).toThrow(ConfigError);
  });

  test("AOT always selects Mini even with a legacy publishJit setting", () => {
    for (const publishJit of [true, false, undefined]) {
      const config = loadAppConfig(app({ publishJit }));
      expect(modeVariant(config, "release", true)).toBe("mini-no-devtools");
      expect(modeVariant(config, "debug", true)).toBe("mini");
      expect(modeVariant(config, "release", false)).toBe("no-devtools");
      expect(config.warnings.some((w) => w.includes("publishJit"))).toBe(publishJit !== undefined);
      const diagnostics = loadAppConfig(app({ publishJit, publishDevtools: true }));
      expect(modeVariant(diagnostics, "release", true)).toBe("mini");
      expect(modeVariant(diagnostics, "release", false)).toBe("standard");
    }
  });

  test('"windows.shaderModel" reaches the payload meta the host reads', () => {
    const meta = (windows?: Record<string, unknown>) =>
      JSON.parse(appMeta(loadAppConfig(app(windows ? { windows } : {})), "standard", null, 0));
    expect(meta({ shaderModel: "6.5" }).shaderModel).toBe("6.5");
    expect(meta().shaderModel).toBeUndefined();
    for (const shaderModel of [true, "6", "6.10", "5.1", 6.5]) {
      expect(() => loadAppConfig(app({ windows: { shaderModel } }))).toThrow('"6.0", "6.1"');
    }
  });

  test("the shader models are the ones the schema and redjs's backend name", () => {
    const schema = JSON.parse(readFileSync(resolve(import.meta.dir, "../../runtime/sk.config.schema.json"), "utf8"));
    expect(schema.properties.windows.properties.shaderModel.enum).toEqual([...SHADER_MODELS]);
    const rs = readFileSync(resolve(import.meta.dir, "../../../vendor/redjs/redjs/webgpu/src/backend.rs"), "utf8");
    const block = rs.slice(
      rs.indexOf("pub const SHADER_MODELS"),
      rs.indexOf("];", rs.indexOf("pub const SHADER_MODELS")),
    );
    expect([...block.matchAll(/\("(6\.\d)",/g)].map((m) => m[1])).toEqual([...SHADER_MODELS]);
  });

  test("an old engine-part selection is an error that points at publishDevtools and the embedding crate", () => {
    for (const windows of [{ without: ["audio"] }, { features: ["audio"] }, { host: "no-devtools" }]) {
      const load = () => loadAppConfig(app({ windows }));
      expect(load).toThrow(ConfigError);
    }
  });
});

test("the engine features are the ones crates/sk-app/src/payload.rs names the host's variant from, after devtools", () => {
  const rs = readFileSync(resolve(import.meta.dir, "../../../crates/sk-app/src/payload.rs"), "utf8");
  const block = rs.slice(rs.indexOf("pub const OPTIONAL"), rs.indexOf("];", rs.indexOf("pub const OPTIONAL")));
  const names = [...block.matchAll(/\("([a-z]+)",/g)].map((m) => m[1]);
  expect(names).toEqual(["devtools", ...ENGINE_FEATURES]);
});

describe("checkHost", () => {
  const info: HostInfo = {
    mode: "prod",
    skathi: CLI_VERSION,
    crate: "0.1.0",
    variant: "standard",
    devtools: true,
    features: ["prod", ...ENGINE_FEATURES],
    jscPin: "test",
    payloadFormat: 1,
    profile: "release",
  };

  test("mini allows DevTools in debug and requires explicit opt-in for a published image", () => {
    const meta = (mode: "debug" | "release", publishDevtools: boolean, devtools = true) => {
      const host: ResolvedHost = {
        exe: "sk-app.exe",
        source: "--workload",
        info: { ...info, variant: "mini", devtools, features: ["native-aot", "no-jsc"] },
      };
      return JSON.parse(appMeta(loadAppConfig(app({ publishDevtools })), "mini", host, 0, [], mode));
    };
    expect(meta("debug", false).publishDevtools).toBe(true);
    expect(meta("debug", false, false).publishDevtools).toBe(false);
    expect(meta("release", false).publishDevtools).toBe(false);
    expect(meta("release", true).publishDevtools).toBe(true);
  });

  test("a host with the whole engine passes", () => {
    expect(checkHost("current.exe", info, "standard", false)).toBeNull();
    expect(checkHost("current.exe", info, null, false)).toBeNull();
  });

  test("an old cached host missing an engine feature is refused", () => {
    const old = { ...info, features: info.features.filter((f) => f !== "webgpu") };
    expect(checkHost("cached.exe", old, null, false)).not.toBeNull();
    expect(checkHost("cached.exe", old, "standard", false)).not.toBeNull();
  });

  test("a trimmed host built from the embedding crate is not one sk build stamps", () => {
    const trimmed = { ...info, variant: "no-audio", features: info.features.filter((f) => f !== "audio") };
    expect(checkHost("trimmed.exe", trimmed, null, false)).not.toBeNull();
  });

  test("a host of another edition is refused even with every engine feature", () => {
    expect(checkHost("slim.exe", { ...info, edition: "mobile" }, "standard", false)).not.toBeNull();
    expect(checkHost("desktop.exe", { ...info, edition: "desktop" }, "standard", false)).toBeNull();
  });

  test("an iot app takes only an iot host, at its own report of what it has", () => {
    const iot: HostInfo = { ...info, edition: "iot", features: ["prod", "audio", "storages"] };
    expect(checkHost("iot", iot, "standard", false, "iot")).toBeNull();
    expect(checkHost("iot", { ...iot, mode: "dev", variant: "dev" }, "dev", false, "iot")).toBeNull();
    expect(checkHost("iot", iot, "standard", false)).not.toBeNull();
    expect(checkHost("desktop", info, "standard", false, "iot")).not.toBeNull();
    expect(checkHost("iot", iot, "no-devtools", false, "iot")).not.toBeNull();
    expect(checkHost("iot", { ...iot, mode: "dev" }, "standard", false, "iot")).not.toBeNull();
    expect(checkHost("iot", { ...iot, skathi: "0.0.1" }, "standard", false, "iot")).not.toBeNull();
  });

  test("a host that predates editions is a desktop host", () => {
    expect(checkHost("old", info, "standard", false, "desktop")).toBeNull();
    expect(checkHost("old", info, "standard", false, "iot")).not.toBeNull();
  });
});

describe('"edition"', () => {
  test("desktop when absent; iot and mobile load; anything else is an error", () => {
    expect(loadAppConfig(app({})).edition).toBe("desktop");
    expect(loadAppConfig(app({ edition: "iot" })).edition).toBe("iot");
    expect(loadAppConfig(app({ edition: "mobile" })).edition).toBe("mobile");
    expect(() => loadAppConfig(app({ edition: "server" }))).toThrow(ConfigError);
  });
});
