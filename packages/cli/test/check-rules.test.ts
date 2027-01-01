import { describe, expect, test } from "bun:test";
import type { Edition } from "../cli/config";
import type { CheckReport } from "../check/schema";
import { parseCheckConfig } from "../check/config";
import { allowedOf } from "../check/permissions";
import { analyzeLoose, analyzeRules, analyzeUnit, lines, only } from "./check-fixtures";

let cached: CheckReport | undefined;
const report = () => (cached ??= analyzeRules());

test("Web Crypto checks literal algorithms per operation and leaves dynamic names and local receivers alone", () => {
  expect(lines(analyzeUnit(["crypto.ts"]), "crypto.ts").filter((line) => line.endsWith("SK6015"))).toEqual([
    "6:SK6015",
    "7:SK6015",
    "8:SK6015",
    "10:SK6015",
    "12:SK6015",
    "16:SK6015",
    "17:SK6015",
    "18:SK6015",
    "20:SK6015",
  ]);
});

test("Web Crypto algorithm names are checked only for the desktop edition; a missing method is reported in every edition", () => {
  const found = lines(analyzeUnit(["crypto.ts"], { edition: "iot" }), "crypto.ts");
  expect(found.filter((line) => line.endsWith("SK6015"))).toEqual(["12:SK6015"]);
});

test("a literal P-256 curve is discouraged only where the edition implements ECDSA and ECDH", () => {
  const sk6016 = (edition: Edition) =>
    lines(analyzeUnit(["crypto-curves.ts"], { edition }), "crypto-curves.ts").filter((l) => l.endsWith("SK6016"));
  expect(sk6016("iot")).toEqual(["2:SK6016", "3:SK6016"]);
  expect(sk6016("desktop")).toEqual([]);
});

describe("SK1xxx: what breaks under AOT", () => {
  test("built-in members replaced, deleted or added to a locked object, also through a destructured alias or a symbol key (SK1001)", () => {
    const sk1001 = lines(report(), "src/builtins.ts").filter((l) => l.endsWith("SK1001"));
    expect(sk1001).toEqual([
      "1:SK1001",
      "4:SK1001",
      "5:SK1001",
      "6:SK1001",
      "7:SK1001",
      "9:SK1001",
      "22:SK1001",
      "23:SK1001",
      "23:SK1001",
      "25:SK1001",
      "25:SK1001",
      "29:SK1001",
      "32:SK1001",
    ]);
  });

  test("redefinition through defineProperty, defineProperties, assign, Reflect and __defineGetter__ (SK1002)", () => {
    expect(lines(report(), "src/builtins.ts").filter((l) => l.endsWith("SK1002"))).toEqual([
      "11:SK1002",
      "12:SK1002",
      "13:SK1002",
      "14:SK1002",
      "30:SK1002",
    ]);
  });

  test("rewired prototypes (SK1003) and replaced or deleted globals (SK1004)", () => {
    const l = lines(report(), "src/builtins.ts");
    expect(l.filter((x) => x.endsWith("SK1003"))).toEqual(["16:SK1003", "17:SK1003"]);
    expect(l.filter((x) => x.endsWith("SK1004"))).toEqual(["19:SK1004", "20:SK1004", "21:SK1004"]);
  });

  test("the reported range is the assignment target", () => {
    const push = only(report(), "SK1001").find((d) => d.file === "src/builtins.ts" && d.range.start.line === 0)!;
    expect(push.range).toEqual({ start: { line: 0, character: 0 }, end: { line: 0, character: 20 } });
    expect(push.package).toBeNull();
  });

  test("user classes, shadowed names, new members, polyfill guards, restores and replaceable built-ins are not reported", () => {
    const aot = (file: string) => lines(report(), file).filter((l) => /:SK[12]/.test(l));
    expect(aot("src/clean.ts")).toEqual([]);
    expect(aot("src/lazy.ts")).toEqual([]);
  });

  test("JavaScript in node_modules is checked and attributed to its package", () => {
    expect(lines(report(), "node_modules/patchy/index.js")).toEqual(["1:SK1001", "13:SK2001"]);
    const d = only(report(), "SK1001").find((x) => x.file === "node_modules/patchy/index.js")!;
    expect(d.package).toEqual({ name: "patchy", version: "1.2.3" });
  });

  test("JavaScript writes cannot make built-ins thenable, but deleting an absent member is harmless", () => {
    const file = "promise-builtins.js";
    expect(lines(analyzeUnit([file]), file).filter((line) => line.includes(":SK1"))).toEqual([
      "1:SK1001",
      "2:SK1002",
      "3:SK1001",
      "4:SK1001",
      "5:SK1002",
      "11:SK1002",
    ]);
  });
});

describe("SK2xxx: what runs slower under AOT", () => {
  test("SK2002 follows a function's own constructor until it is deleted or replaced", () => {
    const file = "function-constructor.js";
    expect(lines(analyzeUnit([file], { aot: true }), file).filter((line) => line.endsWith("SK2002"))).toEqual([
      "2:SK2002",
      "5:SK2002",
      "9:SK2002",
      "15:SK2002",
      "19:SK2002",
    ]);
  });

  test("direct and bound eval, Function constructors, string timers, computed import(), WebAssembly, reload and worklets", () => {
    expect(lines(report(), "src/dynamic.ts")).toEqual([
      "1:SK2001",
      "2:SK2001",
      "3:SK2001",
      "4:SK2002",
      "5:SK2002",
      "6:SK2003",
      "7:SK2004",
      "9:SK2002",
      "10:SK2002",
      "11:SK2002",
      "12:SK2009",
      "13:SK2009",
      "14:SK2010",
      "15:SK2011",
      "17:SK2002",
      "19:SK2011",
      "21:SK2002",
      "22:SK2012",
      "24:SK2001",
      "25:SK2001",
      "26:SK2001",
      "27:SK2001",
      "36:SK2001",
      "37:SK2001",
    ]);
  });

  test("tight loops: a number parameter bounds a counter read as a value (SK2005), indexed stores into a number[] (SK2006), small array callbacks (SK2007), try inside (SK2008)", () => {
    expect(lines(report(), "src/loops.ts")).toEqual([
      "3:SK2005",
      "9:SK2005",
      "15:SK2006",
      "16:SK2006",
      "22:SK2007",
      "23:SK2007",
      "24:SK2007",
      "33:SK2008",
      "76:SK2008",
    ]);
  });

  test("positions inside a .vue file point at the SFC itself", () => {
    const d = only(report(), "SK2001").find((x) => x.file === "src/App.vue")!;
    expect(d.range).toEqual({ start: { line: 5, character: 14 }, end: { line: 5, character: 18 } });
  });

  test("a .svelte file is checked through its component script, not the scripts in its markup", () => {
    const [d, ...rest] = analyzeUnit(["Widget.svelte"]).diagnostics.filter((x) => x.code.startsWith("SK2"));
    expect(rest).toEqual([]);
    expect(d!.code).toBe("SK2001");
    expect(d!.range).toEqual({ start: { line: 2, character: 16 }, end: { line: 2, character: 20 } });
  });
});

describe("SK3xxx: typing quality", () => {
  test("a package without declarations (SK3001)", () => {
    expect(only(report(), "SK3001").map((d) => [d.file, d.package?.name])).toEqual([
      ["node_modules/patchy/package.json", "patchy"],
    ]);
  });

  test("one aggregated diagnostic per package whose declarations use any (SK3002)", () => {
    const [d, ...rest] = only(report(), "SK3002");
    expect(rest).toEqual([]);
    expect(d!.file).toBe("node_modules/loose-types/index.d.ts");
    expect(d!.related.map((r) => r.message)).toEqual(["loose: 2 × `any`", "Options[index]: 1 × `any`"]);
  });

  test("any, implicit any and ts directives in app code, one diagnostic per file (SK3003)", () => {
    const typing = only(report(), "SK3003").find((d) => d.file === "src/typing.ts")!;
    expect(typing.related.map((r) => `${r.range.start.line + 1}:${r.message}`)).toEqual([
      "1:`@ts-ignore`",
      "2:`any`",
      "3:`as any`",
      "6:an implicitly `any` parameter",
    ]);
    const vue = only(report(), "SK3003").find((d) => d.file === "src/App.vue")!;
    expect(vue.related.map((r) => r.message)).toEqual(["an implicitly `any` parameter"]);
  });

  test("catch-all annotations and variables inferred as any count as untyped places (SK3003)", () => {
    const d = only(report(), "SK3003").find((x) => x.file === "src/assertions.ts")!;
    expect(d.related.map((r) => r.range.start.line + 1)).toEqual([20, 20, 20, 23, 25, 26, 27, 30]);
  });

  test("double, unverifiable and non-null assertions, one diagnostic per file and code (SK3005-SK3007)", () => {
    const at = (code: string, file: string) =>
      only(report(), code)
        .filter((d) => d.file === file)
        .flatMap((d) => d.related.map((r) => r.range.start.line + 1));
    expect(at("SK3005", "src/assertions.ts")).toEqual([8, 9, 10]);
    expect(at("SK3006", "src/assertions.ts")).toEqual([11, 12, 13, 49]);
    expect(at("SK3007", "src/assertions.ts")).toEqual([15, 16, 18]);
    expect(lines(report(), "src/Checks.vue")).toEqual(["7:SK3005", "7:SK3007"]);
    expect(lines(report(), "src/Checks.svelte")).toEqual(["2:SK3006"]);
  });

  test("a tsconfig with strict checks off (SK3008), and a catch binding typed any under it (SK3003)", () => {
    const loose = analyzeLoose();
    expect(lines(loose, "tsconfig.json")).toEqual(["6:SK3008"]);
    expect(only(loose, "SK3003").flatMap((d) => d.related.map((r) => r.range.start.line + 1))).toEqual([4]);
    expect(lines(report(), "tsconfig.json")).toEqual([]);
  });

  test("shorthand ambient modules and untyped app JavaScript (SK3004)", () => {
    expect(only(report(), "SK3004").map((d) => [d.file, d.related.map((r) => r.file)])).toEqual([
      ["node_modules/hidden-types/package.json", ["src/main.ts"]],
      ["src/plain.js", ["src/main.ts"]],
      ["src/shims.d.ts", ["src/main.ts"]],
    ]);
  });

  test("summary.typing scores the app and each package", () => {
    const typing = report().summary.typing;
    expect(typing.find((s) => s.package === "loose-types")).toEqual({
      package: "loose-types",
      version: "2.0.0",
      declarations: 4,
      any: 2,
    });
    const app = typing.find((s) => s.package === null)!;
    expect(app.declarations).toBeGreaterThan(app.any);
    expect(app.any).toBeGreaterThan(0);
  });
});

describe("SK6xxx: permissions", () => {
  test("dlopen() names are compared with permissions.ffi", () => {
    expect(lines(report(), "src/native.ts")).toEqual(["10:SK6002", "11:SK6003", "12:SK6002"]);
    expect(only(report(), "SK6002").map((d) => d.message.match(/dlopen\("(\w+)"\)/)?.[1])).toEqual(["curl", "zlib"]);
    expect(lines(report(), "node_modules/native-kit/index.js")).toEqual(["1:SK6005"]);
  });

  test("Process.spawn() and Process.exec() names are compared with permissions.process", () => {
    expect(lines(report(), "src/process.ts")).toEqual(["1:SK6004", "8:SK6002", "9:SK6003"]);
    const none = analyzeRules({ permissions: undefined });
    expect(lines(none, "src/process.ts")).toEqual(["1:SK6001"]);
  });

  test("literal fs paths are compared with permissions.fs, and wide entries are flagged", () => {
    expect(lines(report(), "src/files.ts")).toEqual(["1:SK6009", "8:SK6008", "10:SK6008"]);
    expect(
      only(report(), "SK6008").map((d) => `${d.file}:${d.range.start.line + 1}:${d.range.start.character}`),
    ).toEqual(["node_modules/file-kit/index.js:3:37", "src/files.ts:8:11", "src/files.ts:10:38"]);
    expect(lines(report(), "node_modules/file-kit/index.js")).toEqual(["1:SK6005", "3:SK6008"]);
    expect(only(report(), "SK6009")).toHaveLength(1);
  });

  test('skathi:serial needs "permissions.serial", and "*", a vendor alone or a package importing it is flagged once', () => {
    expect(lines(report(), "src/serial.ts")).toEqual(["1:SK6010"]);
    expect(lines(report(), "node_modules/port-kit/index.js")).toEqual(["1:SK6005"]);
    expect(only(report(), "SK6010")).toHaveLength(1);
    const named = analyzeRules({ permissions: allowedOf({ serial: [{ windows: "COM3" }] }) });
    expect(lines(named, "src/serial.ts")).toEqual([]);
    for (const wide of ["/dev/*", { windows: "COM*" }, { windows: "\\\\.\\com*" }]) {
      const flagged = analyzeRules({ permissions: allowedOf({ serial: ["/dev/ttyUSB0", wide] }) });
      expect(lines(flagged, "src/serial.ts")).toEqual(["1:SK6010"]);
    }
    const narrow = analyzeRules({ permissions: allowedOf({ serial: ["/dev/ttyUSB*", { windows: "COM1*" }] }) });
    expect(lines(narrow, "src/serial.ts")).toEqual([]);
    const byVendor = analyzeRules({ permissions: allowedOf({ serial: [{ usb: { vendorId: "0403" } }] }) });
    expect(lines(byVendor, "src/serial.ts")).toEqual(["1:SK6011"]);
    const byProduct = analyzeRules({
      permissions: allowedOf({ serial: [{ usb: { vendorId: "0403", productId: "6001" } }] }),
    });
    expect(lines(byProduct, "src/serial.ts")).toEqual([]);
    const none = analyzeRules({ permissions: undefined });
    expect(lines(none, "src/serial.ts")).toEqual(["1:SK6001"]);
  });

  test('skathi:hid needs "permissions.hid", and a rule without a product or a package importing it is flagged', () => {
    expect(lines(report(), "src/hid.ts")).toEqual(["1:SK6011"]);
    expect(lines(report(), "node_modules/hid-kit/index.js")).toEqual(["1:SK6005"]);
    const product = analyzeRules({ permissions: allowedOf({ hid: [{ vendorId: "1209", productId: "0001" }] }) });
    expect(lines(product, "src/hid.ts")).toEqual([]);
    const byInterface = analyzeRules({ permissions: allowedOf({ hid: [{ vendorId: "1209", interface: 2 }] }) });
    expect(lines(byInterface, "src/hid.ts")).toEqual(["1:SK6011"]);
    const none = analyzeRules({ permissions: allowedOf({ serial: ["COM3"] }) });
    expect(lines(none, "src/hid.ts")).toEqual(["1:SK6001"]);
  });

  test('skathi:usb needs "permissions.usb", and a rule without a product, a protected class or a package importing it is flagged', () => {
    expect(lines(report(), "src/usb.ts")).toEqual(["1:SK6011", "1:SK6012"]);
    expect(lines(report(), "node_modules/usb-kit/index.js")).toEqual(["1:SK6005"]);
    const product = analyzeRules({ permissions: allowedOf({ usb: [{ vendorId: "1209", productId: "0001" }] }) });
    expect(lines(product, "src/usb.ts")).toEqual([]);
    const twoClasses = analyzeRules({
      permissions: allowedOf({ usb: [{ vendorId: "1209", productId: "0001", protectedInterfaces: ["dfu", "cdc"] }] }),
    });
    expect(lines(twoClasses, "src/usb.ts")).toEqual(["1:SK6012", "1:SK6012"]);
    const byInterface = analyzeRules({ permissions: allowedOf({ usb: [{ vendorId: "1209", interfaces: [3] }] }) });
    expect(lines(byInterface, "src/usb.ts")).toEqual(["1:SK6011"]);
    const none = analyzeRules({ permissions: allowedOf({ hid: [{ vendorId: "1209", productId: "0001" }] }) });
    expect(lines(none, "src/usb.ts")).toEqual(["1:SK6001"]);
  });

  test('socket classes of skathi:network need "permissions.network", literal destinations are checked, and the status object needs nothing', () => {
    expect(lines(report(), "src/sockets.ts")).toEqual(["1:SK6014", "4:SK6013", "6:SK6013"]);
    expect(lines(report(), "src/status.ts")).toEqual([]);
    expect(lines(report(), "node_modules/socket-kit/index.js")).toEqual(["1:SK6005"]);
    expect(only(report(), "SK6014")).toHaveLength(1);
    const narrow = analyzeRules({
      permissions: allowedOf({ network: { tcp: ["192.168.1.0/24:502", "*.plant.local:1883", "plant.local:1883"] } }),
    });
    expect(lines(narrow, "src/sockets.ts")).toEqual(["7:SK6013"]);
    for (const wide of ["*:*", "0.0.0.0/0:502", "[::/0]:502"]) {
      const flagged = analyzeRules({ permissions: allowedOf({ network: { tcp: ["192.168.1.50:502", wide] } }) });
      expect(lines(flagged, "src/sockets.ts")).toContain("1:SK6014");
    }
    const malformed = analyzeRules({ permissions: allowedOf({ network: { tcp: ["127.1:502"] } }) });
    expect(lines(malformed, "src/sockets.ts")).toEqual(["1:SK6001"]);
    const none = analyzeRules({ permissions: undefined });
    expect(lines(none, "src/sockets.ts")).toEqual(["1:SK6001"]);
    expect(lines(none, "src/status.ts")).toEqual([]);
    expect(lines(none, "src/lazy-sockets.ts")).toEqual(["1:SK6001"]);
    expect(lines(none, "src/lazy-status.ts")).toEqual([]);
    expect(lines(report(), "src/socket-forms.ts")).toEqual(["5:SK6013", "7:SK6013"]);
    expect(lines(report(), "src/lazy-sockets.ts")).toEqual([]);
    expect(lines(report(), "node_modules/socket-kit/lazy.js")).toEqual(["1:SK6005"]);
  });

  test("without permissions the import is the error, and check.allow cannot hide it", () => {
    const none = analyzeRules({ permissions: undefined, allow: new Map([["SK6001", ["src/**"]]]) });
    expect(lines(none, "src/native.ts")).toEqual(["1:SK6001"]);
    expect(parseCheckConfig({ allow: { SK6001: ["src/**"] } }).problems).toHaveLength(1);
  });
});

describe("SK7xxx: skathi:numeric", () => {
  test("two different number types in one operator, and not a type with itself, a literal or a plain number", () => {
    expect(lines(report(), "src/numeric.ts")).toEqual(["6:SK7001", "6:SK7001", "6:SK7001", "6:SK7001", "7:SK7001"]);
    expect(only(report(), "SK7001")[0]!.range.start.character).toBe("export const mixed = [".length);
  });
});

describe("suppression and scope", () => {
  test('"check.allow" hides diagnostics by package name and by glob, and counts them', () => {
    expect(report().summary.suppressed).toBe(2);
    expect(lines(report(), "src/legacy/timers.ts")).toEqual([]);
    expect(report().diagnostics.some((d) => d.package?.name === "evil-eval")).toBe(false);
    const all = analyzeRules({ allow: new Map() });
    expect(all.summary.suppressed).toBe(0);
    expect(lines(all, "src/legacy/timers.ts")).toEqual(["1:SK2003"]);
    expect(lines(all, "node_modules/evil-eval/index.js")).toEqual(["1:SK2001"]);
  });

  test("--no-deps checks the app's own code only", () => {
    const own = analyzeRules({ deps: false });
    expect(own.diagnostics.filter((d) => d.package !== null)).toEqual([]);
    expect(own.diagnostics.some((d) => d.code === "SK3001" || d.code === "SK3002")).toBe(false);
    expect(own.summary.packages).toBe(0);
    expect(own.summary.typing.every((s) => s.package === null)).toBe(true);
    expect(lines(own, "src/builtins.ts")).toEqual(lines(report(), "src/builtins.ts"));
  });
});
