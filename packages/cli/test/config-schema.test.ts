// packages/runtime/sk.config.schema.json is written by hand; these hold it to the keys loadAppConfig knows.

import { afterAll, describe, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  FFI_PERMISSION_KEYS,
  FS_PERMISSION_KEYS,
  HID_RULE_KEYS,
  loadAppConfig,
  MACOS_KEYS,
  NETWORK_PERMISSION_KEYS,
  PACK_KEYS,
  PERMISSION_KEYS,
  PROCESS_PERMISSION_KEYS,
  SERIAL_USB_KEYS,
  USB_RULE_KEYS,
  TOP_LEVEL,
  WINDOWS_KEYS,
} from "../cli/config";
import { CONFIG_SCHEMA, create } from "../cli/create";
import { FILE_ASSOCIATION_KEYS, PACKAGE_KEYS, platformKeys, PROTOCOL_KEYS } from "../cli/package/config";
import { APP_INSTALLER_KEYS, MSIX_KEYS } from "../cli/package/msix";
import { NSIS_KEYS } from "../cli/package/nsis";
import { PLATFORMS } from "../cli/platform";

interface Schema {
  type?: string;
  properties?: Record<string, Schema>;
  items?: Schema;
  additionalProperties?: boolean | Schema;
  patternProperties?: Record<string, Schema>;
  description?: string;
  $ref?: string;
  definitions?: Record<string, Schema>;
}

const SCHEMA_PATH = resolve(import.meta.dir, "../../runtime/sk.config.schema.json");
const schema = JSON.parse(readFileSync(SCHEMA_PATH, "utf8")) as Schema;
const props = (s: Schema | undefined): string[] => Object.keys(s?.properties ?? {}).sort();
const sorted = (keys: Iterable<string>) => [...keys].sort();

const dirs: string[] = [];
afterAll(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));
const tmp = () => {
  const d = mkdtempSync(join(tmpdir(), "sk-schema-"));
  dirs.push(d);
  return d;
};

describe("the schema and the loader know the same keys", () => {
  test("top level", () => {
    expect(props(schema).filter((k) => k !== "$schema")).toEqual(sorted(TOP_LEVEL));
  });

  test("windows, macos and a pack, where unknown keys are errors", () => {
    const windows = schema.properties?.windows;
    const macos = schema.properties?.macos;
    const pack = schema.properties?.packs?.items;
    expect(props(windows)).toEqual(sorted(WINDOWS_KEYS));
    expect(props(macos)).toEqual(sorted(MACOS_KEYS));
    expect(props(pack)).toEqual(sorted(PACK_KEYS));
    const permissions = schema.properties?.permissions;
    expect(props(permissions)).toEqual(sorted(PERMISSION_KEYS));
    expect(props(permissions?.properties?.ffi?.items)).toEqual(sorted(FFI_PERMISSION_KEYS));
    expect(props(permissions?.properties?.process?.items)).toEqual(sorted(PROCESS_PERMISSION_KEYS));
    expect(props(permissions?.properties?.fs)).toEqual(sorted(FS_PERMISSION_KEYS));
    expect(props(permissions?.properties?.network)).toEqual(sorted(NETWORK_PERMISSION_KEYS));
    const serialRule = schema.definitions?.serialRule as { oneOf?: Schema[] } | undefined;
    const usb = serialRule?.oneOf?.find((s) => s.properties?.usb)?.properties?.usb;
    expect(props(usb)).toEqual(sorted(SERIAL_USB_KEYS));
    expect(props(schema.definitions?.hidRule)).toEqual(sorted(HID_RULE_KEYS));
    expect(props(schema.definitions?.usbRule)).toEqual(sorted(USB_RULE_KEYS));
    for (const s of [windows, macos, pack]) {
      expect(s?.additionalProperties).toBe(false);
      expect(Object.keys(s?.patternProperties ?? {})).toEqual(["^\\$"]);
    }
  });

  test("package and the options of its Windows formats", () => {
    const pkg = schema.properties?.package;
    expect(props(pkg)).toEqual(sorted(PACKAGE_KEYS));
    expect(props(pkg?.properties?.fileAssociations?.items)).toEqual(sorted(FILE_ASSOCIATION_KEYS));
    const protocol = (pkg?.properties?.protocols?.items as { oneOf?: Schema[] } | undefined)?.oneOf?.find(
      (b) => b.properties,
    );
    expect(props(protocol)).toEqual(sorted(PROTOCOL_KEYS));
    for (const platform of PLATFORMS)
      expect(props(pkg?.properties?.[platform])).toEqual(sorted(platformKeys(platform)));
    const { msix, nsis } = pkg?.properties?.windows?.properties ?? {};
    expect(props(nsis)).toEqual(sorted(NSIS_KEYS));
    expect(props(msix)).toEqual(sorted(MSIX_KEYS));
    expect(props(msix?.properties?.appInstaller)).toEqual(sorted(APP_INSTALLER_KEYS));
  });

  test("every key has a description", () => {
    const missing: string[] = [];
    const visit = (s: Schema, path: string) => {
      for (const [key, child] of Object.entries(s.properties ?? {})) {
        const where = `${path}${key}`;
        const target = child.$ref ? schema.definitions?.[child.$ref.replace("#/definitions/", "")] : child;
        if (!child.description && !target?.description) missing.push(where);
        visit(child, `${where}.`);
        if (child.items) visit(child.items, `${where}[].`);
      }
    };
    visit(schema, "");
    expect(missing).toEqual([]);
  });
});

test("the schema and the CSS custom data ship in @skathi-native/runtime", () => {
  const runtime = resolve(import.meta.dir, "../../runtime");
  const pkg = JSON.parse(readFileSync(join(runtime, "package.json"), "utf8")) as {
    files: string[];
    exports: Record<string, string>;
  };
  for (const file of ["sk.config.schema.json", "css-data.json"]) {
    expect(pkg.files).toContain(file);
    expect(pkg.exports[`./${file}`]).toBe(`./${file}`);
  }
  const css = JSON.parse(readFileSync(join(runtime, "css-data.json"), "utf8")) as {
    version: number;
    properties: { name: string; description: string; values?: { name: string; description: string }[] }[];
  };
  expect(css.version).toBe(1.1);
  for (const p of css.properties) {
    expect(p.description.length).toBeGreaterThan(0);
    for (const v of p.values ?? []) expect(v.description.length).toBeGreaterThan(0);
  }
});

describe("Windows signing config", () => {
  const root = tmp();
  const configPath = join(tmp(), "outside.json");
  writeFileSync(join(root, "main.ts"), "");
  function load(sign: Record<string, unknown>) {
    writeFileSync(configPath, JSON.stringify({ windows: { sign } }));
    return loadAppConfig(root, { configPath }).windows.sign;
  }

  test("the PFX path stays relative to the app root with an external config", () => {
    expect(load({ provider: "pfx", file: "../keys/app.pfx", passwordEnv: "APP_PFX_PASSWORD" })).toEqual({
      provider: "pfx",
      file: resolve(root, "../keys/app.pfx"),
      passwordEnv: "APP_PFX_PASSWORD",
    });
  });

  test("the Windows store provider accepts a pasted thumbprint and an explicit store location", () => {
    const thumbprint = "00112233445566778899AABBCCDDEEFF00112233";
    const pasted = "\u200e" + thumbprint.toLowerCase().match(/../g)!.join(": ");
    expect(load({ provider: "windows-store", thumbprint: pasted, storeLocation: "LocalMachine" })).toEqual({
      provider: "windows-store",
      thumbprint,
      storeLocation: "LocalMachine",
    });
  });

  test("invalid and mixed provider options fail without disclosing values", () => {
    const thumbprint = "0".repeat(40);
    const bad = [
      { provider: "pfx" },
      { provider: "pfx", file: "  " },
      { provider: "pfx", file: "app.pfx", passwordEnv: "A=B" },
      { provider: "pfx", file: "app.pfx", password: "secret-text" },
      { provider: "pfx", file: "app.pfx", credentials: "powershell" },
      { provider: "windows-store" },
      { provider: "windows-store", thumbprint: "secret-text" },
      { provider: "windows-store", thumbprint, storeLocation: "Other" },
      { provider: "windows-store", thumbprint, file: "app.pfx" },
      { provider: "azure-key-vault", file: "app.pfx" },
    ];
    for (const sign of bad) {
      expect(() => load(sign)).toThrow(/sign|thumbprint|PFX|store location/);
      expect(() => load(sign)).not.toThrow(/secret-text/);
    }
  });
});

describe("window placement", () => {
  const load = (window: Record<string, unknown>) => {
    const dir = tmp();
    writeFileSync(join(dir, "main.ts"), "");
    const config = { name: "p", version: "1.0.0", windows: { icon: "main.ts" }, window };
    writeFileSync(join(dir, "sk.config.json"), JSON.stringify(config));
    return loadAppConfig(dir);
  };

  test("x, y, center and monitor load; values the host cannot place by are refused", () => {
    expect(load({ x: 40, y: -10, monitor: 1 }).warnings).toEqual([]);
    expect(load({ center: true, monitor: "cursor" }).warnings).toEqual([]);
    for (const bad of [{ x: "40" }, { center: "yes" }, { monitor: "left" }, { monitor: -1 }, { monitor: 1.5 }]) {
      expect(() => load(bad)).toThrow(/window\.(x|center|monitor)/);
    }
  });

  test("center with x/y warns that it wins", () => {
    expect(load({ center: true, x: 10 }).warnings.join("\n")).toContain('"window.center": true');
  });
});

describe("$schema", () => {
  test("the loader takes it without a warning", () => {
    const dir = tmp();
    writeFileSync(join(dir, "main.ts"), "");
    writeFileSync(
      join(dir, "sk.config.json"),
      JSON.stringify({ $schema: CONFIG_SCHEMA, name: "s", version: "1.0.0", windows: { icon: "main.ts" } }),
    );
    expect(loadAppConfig(dir).warnings).toEqual([]);
  });

  test("sk create writes it first, and only keys the schema knows", () => {
    const dir = join(tmp(), "app");
    create(dir, { platforms: ["windows", "macos"] });
    const config = JSON.parse(readFileSync(join(dir, "sk.config.json"), "utf8")) as Record<string, unknown>;
    expect(Object.keys(config)[0]).toBe("$schema");
    expect(config.$schema).toBe(CONFIG_SCHEMA);
    expect(CONFIG_SCHEMA.endsWith("/@skathi-native/runtime/sk.config.schema.json")).toBe(true);
    for (const key of Object.keys(config)) expect(props(schema)).toContain(key);
    for (const block of ["windows", "macos"] as const) {
      for (const key of Object.keys(config[block] as object)) expect(props(schema.properties?.[block])).toContain(key);
    }
  });
});
