import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { repoSkAot } from "../aot/native";
import { loadPin, pinnedCompilerInfo } from "../aot/pin";
import { nativeInput, PRELUDES_TRANSFORM, TRANSFORM } from "../aot/transform";
import { hostAot } from "../cli/aot-build";
import { checkHost, CLI_VERSION, resolveEmbedderHost, resolveMiniHost, type HostInfo } from "../cli/host";
import { APP_SECTIONS, readImageSections } from "../cli/image-sections";
import { loadPayload } from "../cli/payload-info";
import { readPe } from "../cli/pe";
import { KIND, NAMES } from "../cli/skpk";

const repo = resolve(import.meta.dir, "../../..");
const compiler = repoSkAot(repo);
const pin = pinnedCompilerInfo(loadPin(), "x86_64-windows");
const sha = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex");
const preludes = ["globalThis.first = 1;", "globalThis.second = 2;"] as const;
const aot = { ...pin, transform: TRANSFORM, preludeScripts: preludes, preludeSha256: sha(preludes.join("\0")) };
const info: HostInfo = {
  mode: "prod",
  skathi: CLI_VERSION,
  crate: CLI_VERSION,
  variant: "mini",
  devtools: false,
  features: ["native-aot", "no-jsc", "no-devtools"],
  jscPin: pin.engine,
  payloadFormat: 3,
  profile: "compact",
  aot,
};

test("mini requires the SDK's AOT pin and both preludes, and cannot be selected as a regular host", () => {
  const host = { exe: "sk-app.exe", source: "repo", info } as const;
  expect(checkHost(host.exe, info, "standard", true)).toContain("mini");
  expect(checkHost(host.exe, info, null, true)).toContain("mini");
  expect(hostAot(host)).toEqual(aot);
  expect(() => hostAot({ ...host, info: { ...info, aot: { ...aot, tableId: "stale" } } })).toThrow("tableId");
  expect(() =>
    hostAot({ ...host, info: { ...info, aot: { ...pin, transform: TRANSFORM, preludeSha256: "" } } }),
  ).toThrow("preludes");
});

test.skipIf(process.platform !== "win32" || process.arch !== "x64" || !existsSync(compiler))(
  "sk build --mini validates the normal image before stamping and keeps JS out of the payload",
  () => {
    const root = mkdtempSync(join(tmpdir(), "sk-mini-image-"));
    try {
      const source = join(root, "host.ts");
      const host = join(root, "host.exe");
      const reply = join(root, "host.json");
      const checked = join(root, "checked.json");
      writeFileSync(reply, JSON.stringify(info));
      writeFileSync(
        source,
        `
        import { readFileSync, writeFileSync } from "node:fs";
        const [command, ...args] = process.argv.slice(2);
        if (command === "--sk-host-info") console.log(readFileSync(${JSON.stringify(reply)}, "utf8"));
        else if (command === "--sk-check-image") {
          writeFileSync(${JSON.stringify(checked)}, JSON.stringify(args));
          if (process.env.REJECT_IMAGE === "1") {
            console.error("unsupported image operation");
            process.exit(1);
          }
          console.log("Unsupported AOT entries in shared stubs");
        } else process.exit(2);
      `,
      );
      const built = Bun.spawnSync([process.execPath, "build", "--compile", source, "--outfile", host]);
      expect(built.exitCode, built.stderr.toString()).toBe(0);
      expect(() => resolveEmbedderHost(host, true)).toThrow("--mini");
      writeFileSync(reply, JSON.stringify({ ...info, features: ["native-aot"] }));
      expect(() => resolveMiniHost(host, true)).toThrow("no-jsc");
      writeFileSync(reply, JSON.stringify(info));
      expect(resolveMiniHost(host).info.devtools).toBe(false);
      writeFileSync(reply, JSON.stringify({ ...info, devtools: true }));
      expect(() => resolveMiniHost(host)).toThrow("--mini");
      writeFileSync(reply, JSON.stringify({ ...info, devtools: true, features: ["native-aot", "no-jsc"] }));
      expect(resolveMiniHost(host).info.devtools).toBe(true);
      const target = resolve(import.meta.dir, "../templates/minimal");
      const sk = resolve(import.meta.dir, "../cli/sk.ts");
      const out = join(root, "dist");
      const exe = join(out, "minimal.exe");
      const work = join(out, ".sk");
      const image = join(work, "aot", "app.image");
      const manifest = join(work, "aot", "app.native.json");
      const build = (reject: boolean) =>
        Bun.spawnSync(
          [process.execPath, sk, "build", target, "--mini", "--out", out, "--aot-compiler", compiler, "--json"],
          {
            windowsHide: true,
            env: { ...process.env, SK_MINI_HOST: host, SK_HOST_OFFLINE: "1", REJECT_IMAGE: reject ? "1" : "0" },
          },
        );
      const rejected = build(true);
      expect(rejected.exitCode).not.toBe(0);
      expect(rejected.stderr.toString()).toContain("unsupported image operation");
      expect(JSON.parse(readFileSync(checked, "utf8"))).toEqual([image, manifest]);
      expect(existsSync(exe)).toBe(false);
      const result = build(false);
      expect(result.exitCode, result.stderr.toString()).toBe(0);
      expect(JSON.parse(result.stdout.toString())).toMatchObject({
        exe,
        variant: "mini",
        warnings: expect.arrayContaining(["Unsupported AOT entries in shared stubs"]),
        host: { source: "SK_MINI_HOST" },
        native: { manifest, container: null },
      });
      const bundle = readFileSync(join(work, "app.prod.js"), "utf8");
      expect(readFileSync(join(work, "aot", "native-input.js"), "utf8")).toBe(nativeInput(bundle, preludes).code);
      const { payload, info: app } = loadPayload(exe);
      expect(app).toMatchObject({
        aot: true,
        format: 3,
        meta: { entry: "src/main.ts", host: { variant: "mini" }, publishDevtools: true },
      });
      expect(payload.entries.map((entry) => entry.name).sort()).toEqual(
        [NAMES.META, NAMES.WINDOW, NAMES.NATIVE_MANIFEST, "assets/hello.txt"].sort(),
      );
      const packed = payload.bytes(payload.find(KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST)!);
      expect(Buffer.from(packed)).toEqual(readFileSync(manifest));
      expect(JSON.parse(new TextDecoder().decode(packed))).toMatchObject({
        schema: "skathi.native-aot",
        transform: PRELUDES_TRANSFORM,
        place: "executable",
        image: "",
        sourceBundleSha256: sha(bundle),
        preludeSha256: aot.preludeSha256,
        imageSha256: sha(readFileSync(image)),
      });
      expect(readPe(exe).sections.map((s) => s.name)).toEqual(expect.arrayContaining(Object.values(APP_SECTIONS)));
      expect(sha(readImageSections(readFileSync(exe), APP_SECTIONS)!)).toBe(sha(readFileSync(image)));
    } finally {
      rmSync(root, { force: true, recursive: true });
    }
  },
  120_000,
);
