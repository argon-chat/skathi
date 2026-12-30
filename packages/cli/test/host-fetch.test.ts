import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cachedHost, HostError, imageTemplatePath, type HostInfo } from "../cli/host";
import {
  aotCompilerAssetName,
  cachedAotCompiler,
  fetchAotCompiler,
  fetchHost,
  groupManifest,
  hostAssetName,
  icuAssetName,
  imageTemplateAssetName,
  manifestHosts,
  sha256,
  type HostManifest,
  type HostManifestEntry,
} from "../cli/host-fetch";

const VERSION = "9.9.9-test";
const host = new TextEncoder().encode("MZ pretend host");
const info: HostInfo = {
  mode: "prod",
  skathi: VERSION,
  crate: "0.1.0",
  variant: "standard",
  devtools: true,
  features: ["prod"],
  jscPin: "pin",
  payloadFormat: 1,
  profile: "release",
};
const file = hostAssetName("windows", "x64", "standard");

let served: Record<string, Uint8Array<ArrayBuffer>> = {};
const seen: { path: string; auth: string | null }[] = [];

const server = Bun.serve({
  port: 0,
  fetch(req) {
    const url = new URL(req.url);
    seen.push({ path: url.pathname, auth: req.headers.get("authorization") });
    if (url.pathname === `/repos/o/r/releases/tags/v${VERSION}`) {
      const assets = Object.entries(served).map(([name, bytes]) => ({
        name,
        size: bytes.length,
        url: `${url.origin}/assets/${name}`,
      }));
      return Response.json({ assets });
    }
    const name = url.pathname.replace(/^\/assets\//, "");
    const bytes = served[name];
    if (!bytes || req.headers.get("accept") !== "application/octet-stream") return new Response("no", { status: 404 });
    return new Response(bytes);
  },
});

const saved: Record<string, string | undefined> = {};
const ENV = ["SK_HOST_API", "SK_HOST_REPO", "GH_TOKEN", "GITHUB_TOKEN", "LOCALAPPDATA", "XDG_CACHE_HOME"];
let cache: string;

beforeAll(() => {
  for (const k of ENV) saved[k] = process.env[k];
});

afterEach(() => {
  rmSync(cache, { recursive: true, force: true });
  for (const k of ENV) {
    if (saved[k] === undefined) delete process.env[k];
    else process.env[k] = saved[k];
  }
});

afterAll(() => server.stop(true));

function publish(manifest: Partial<HostManifest> = {}, bytes: Uint8Array<ArrayBuffer> = host) {
  cache = mkdtempSync(join(tmpdir(), "sk-host-fetch-"));
  process.env.LOCALAPPDATA = cache;
  process.env.XDG_CACHE_HOME = cache;
  process.env.SK_HOST_API = server.url.href;
  process.env.SK_HOST_REPO = "o/r";
  delete process.env.GH_TOKEN;
  delete process.env.GITHUB_TOKEN;
  seen.length = 0;
  const m: HostManifest = {
    skathi: VERSION,
    hosts: [
      { platform: "windows", arch: "x64", variant: "standard", file, sha256: sha256(host), size: host.length, info },
    ],
    ...manifest,
  };
  served = {
    "hosts.json": new TextEncoder().encode(JSON.stringify(m)),
    [file]: Bun.gzipSync(bytes),
  };
}

const fetchStandard = () => fetchHost({ variant: "standard", version: VERSION, platform: "windows", arch: "x64" });

test("Intel macOS fails before requesting a host manifest", async () => {
  publish();
  await expect(fetchHost({ variant: "dev", version: VERSION, platform: "macos", arch: "x64" })).rejects.toThrow(
    "Apple silicon",
  );
  expect(seen).toHaveLength(0);
});

test("downloads the host, checks it against hosts.json and caches it with its host.json", async () => {
  publish();
  process.env.GH_TOKEN = "t0ken";
  const { path } = await fetchStandard();
  expect(path).toBe(cachedHost(VERSION, "standard", "windows"));
  expect(new Uint8Array(readFileSync(path))).toEqual(host);
  expect(JSON.parse(readFileSync(join(path, "..", "host.json"), "utf8"))).toEqual(info);
  expect(seen.every((s) => s.auth === "Bearer t0ken")).toBe(true);
});

test("Mini workloads and their worker image templates have separate cache entries", async () => {
  expect(imageTemplateAssetName("macos", "arm64")).toBe("sk-image-template-macos-arm64.dylib.gz");
  expect(imageTemplatePath({ exe: join("arm64", "sk-host") }, "macos")).toBe(join("arm64", "libskimage.dylib"));
  expect(aotCompilerAssetName("macos", "arm64")).toBe("sk-aot-macos-arm64.gz");
  const template = new TextEncoder().encode("empty skimage.dll");
  const templateFile = imageTemplateAssetName("windows", "x64");
  const variants = ["mini", "mini-no-devtools"];
  publish({
    hosts: variants.map((variant) => ({
      platform: "windows",
      arch: "x64",
      variant,
      file: hostAssetName("windows", "x64", variant),
      sha256: sha256(host),
      size: host.length,
      info: { ...info, variant, devtools: variant === "mini" },
      imageTemplate: { file: templateFile, sha256: sha256(template), size: template.length },
    })),
  });
  served[templateFile] = Bun.gzipSync(template);
  for (const variant of variants) {
    served[hostAssetName("windows", "x64", variant)] = Bun.gzipSync(host);
    const { path } = await fetchHost({ variant, version: VERSION, platform: "windows", arch: "x64" });
    expect(path).toBe(cachedHost(VERSION, variant, "windows"));
    expect(new Uint8Array(readFileSync(join(path, "..", "skimage.dll")))).toEqual(template);
  }
  expect(existsSync(cachedHost(VERSION, "standard", "windows"))).toBe(false);
});

test("a host that does not match its sha256 is not cached", async () => {
  publish({}, new TextEncoder().encode("MZ something else"));
  await expect(fetchStandard()).rejects.toThrow();
  expect(existsSync(cachedHost(VERSION, "standard", "windows"))).toBe(false);
});

test("a Linux host is named without .exe and cached under the XDG cache", async () => {
  const elf = new Uint8Array([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  const linuxFile = hostAssetName("linux", "x64", "standard");
  expect(linuxFile).toBe("sk-host-linux-x64-standard.gz");
  expect(file).toBe("sk-host-windows-x64-standard.exe.gz");
  publish({
    hosts: [
      {
        platform: "linux",
        arch: "x64",
        variant: "standard",
        file: linuxFile,
        sha256: sha256(elf),
        size: elf.length,
        info,
      },
    ],
  });
  served[linuxFile] = Bun.gzipSync(elf);
  const { path } = await fetchHost({ variant: "standard", version: VERSION, platform: "linux", arch: "x64" });
  expect(path).toBe(join(cache, "skathi", "hosts", VERSION, "standard", "sk-host"));
  expect(new Uint8Array(readFileSync(path))).toEqual(elf);
  await expect(fetchStandard()).rejects.toThrow();
});

test("a host that links only the root ICU locale is cached with the full ICU data beside it", async () => {
  const data = new TextEncoder().encode("pretend icudt79l.dat");
  const icuFile = icuAssetName("windows", "x64");
  const rootInfo: HostInfo = { ...info, icu: { linked: "root", package: "icudt79l" } };
  const icu = { file: icuFile, sha256: sha256(data), size: data.length };
  const entry = {
    platform: "windows" as const,
    arch: "x64",
    variant: "standard",
    file,
    sha256: sha256(host),
    size: host.length,
  };
  publish({ hosts: [{ ...entry, info: rootInfo, icu }] });
  served[icuFile] = Bun.gzipSync(data);
  const { path } = await fetchStandard();
  expect(new Uint8Array(readFileSync(join(path, "..", "icudt79l.dat")))).toEqual(data);

  publish({ hosts: [{ ...entry, info: rootInfo, icu: { ...icu, sha256: "0".repeat(64) } }] });
  served[icuFile] = Bun.gzipSync(data);
  await expect(fetchStandard()).rejects.toThrow();
  expect(existsSync(join(cachedHost(VERSION, "standard", "windows"), "..", "icudt79l.dat"))).toBe(false);
});

test("sk-aot comes from the same release, checked and cached with what it compiles for", async () => {
  const compiler = new TextEncoder().encode("MZ pretend sk-aot");
  const compilerFile = aotCompilerAssetName("windows", "x64");
  expect(compilerFile).toBe("sk-aot-windows-x64.exe.gz");
  const compiles = { target: "x86_64-windows", frontend: "f", engine: "e", tableId: "t", compileOptions: "o" };
  const entry = {
    platform: "windows" as const,
    arch: "x64",
    file: compilerFile,
    sha256: sha256(compiler),
    size: compiler.length,
  };
  const fetchCompiler = () => fetchAotCompiler({ version: VERSION, platform: "windows", arch: "x64" });

  publish({ aot: [{ ...entry, info: compiles }] });
  served[compilerFile] = Bun.gzipSync(compiler);
  const { path, info: got } = await fetchCompiler();
  expect(path).toBe(cachedAotCompiler(VERSION, "windows"));
  expect(new Uint8Array(readFileSync(path))).toEqual(compiler);
  expect(got).toEqual(compiles);
  expect(JSON.parse(readFileSync(join(path, "..", "compiler.json"), "utf8"))).toEqual(compiles);

  publish({ aot: [{ ...entry, sha256: "0".repeat(64), info: compiles }] });
  served[compilerFile] = Bun.gzipSync(compiler);
  await expect(fetchCompiler()).rejects.toThrow();
  expect(existsSync(cachedAotCompiler(VERSION, "windows"))).toBe(false);

  publish();
  await expect(fetchCompiler()).rejects.toThrow();
});

describe("editions", () => {
  const iotHost = new Uint8Array([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 9]);
  const iotInfo: HostInfo = { ...info, mode: "dev", variant: "dev", edition: "iot" };
  const iotFile = hostAssetName("linux", "arm64", "dev", "iot");
  const iotEntry: HostManifestEntry = {
    platform: "linux",
    arch: "arm64",
    variant: "dev",
    file: iotFile,
    sha256: sha256(iotHost),
    size: iotHost.length,
    info: iotInfo,
  };
  const desktopEntry: HostManifestEntry = {
    platform: "linux",
    arch: "arm64",
    variant: "dev",
    file: hostAssetName("linux", "arm64", "dev"),
    sha256: sha256(host),
    size: host.length,
    info: { ...info, mode: "dev", variant: "dev" },
  };
  const fetchIot = (arch = "arm64") =>
    fetchHost({ variant: "dev", edition: "iot", version: VERSION, platform: "linux", arch });

  test("a manifest files every host by the edition it reports, desktop in hosts", () => {
    const manifest = groupManifest(VERSION, [desktopEntry, iotEntry], []);
    expect(manifest.hosts).toEqual([desktopEntry]);
    expect(manifest.editions).toEqual({ iot: [iotEntry] });
    expect(manifestHosts(manifest, "iot")).toEqual([iotEntry]);
    expect(manifestHosts(manifest)).toEqual([desktopEntry]);
    expect(groupManifest(VERSION, [desktopEntry], []).editions).toBeUndefined();
    expect(manifestHosts({ skathi: VERSION, hosts: [desktopEntry] }, "iot")).toEqual([]);
  });

  test("an iot host comes from editions and is cached apart from the desktop host", async () => {
    publish({ hosts: [desktopEntry], editions: { iot: [iotEntry] } });
    served[iotFile] = Bun.gzipSync(iotHost);
    served[desktopEntry.file] = Bun.gzipSync(host);
    const { path, info: got } = await fetchIot();
    expect(got.edition).toBe("iot");
    expect(path).toBe(cachedHost(VERSION, "dev", "linux", "iot"));
    expect(path).not.toBe(cachedHost(VERSION, "dev", "linux"));
    expect(new Uint8Array(readFileSync(path))).toEqual(iotHost);
    const desktop = await fetchHost({ variant: "dev", version: VERSION, platform: "linux", arch: "arm64" });
    expect(new Uint8Array(readFileSync(desktop.path))).toEqual(host);
  });

  test("a desktop fetch never takes an iot host, and an edition without a host for the platform fails", async () => {
    publish({ hosts: [], editions: { iot: [iotEntry] } });
    served[iotFile] = Bun.gzipSync(iotHost);
    await expect(fetchHost({ variant: "dev", version: VERSION, platform: "linux", arch: "arm64" })).rejects.toThrow(
      HostError,
    );
    await expect(fetchIot("x64")).rejects.toThrow(HostError);
    publish();
    await expect(fetchIot()).rejects.toThrow(HostError);
  });
});
