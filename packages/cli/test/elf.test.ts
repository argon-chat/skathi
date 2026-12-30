// `sk build` for Linux: the payload appended to a copy of the host ELF, found by its trailer the way
// crates/sk-payload `appended` finds it. Runs on any OS: the host is a fake ELF header.

import { afterAll, describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, summary } from "../cli/build-app";
import { loadAppConfig } from "../cli/config";
import {
  appendedPayload,
  appendedPayloadOf,
  elfApplication,
  elfKernels,
  elfMachine,
  elfMachineOf,
  stampElf,
  trailer,
  TRAILER_SIZE,
} from "../cli/elf";
import { scriptContainerName } from "../cli/image-sections";
import { elfScriptLibrary } from "../cli/image-elf";
import { cachedHost, crossHostInfo, isStamped, resolveHost } from "../cli/host";
import { currentPlatform, hostsFor, parsePlatform, repoHostExe } from "../cli/platform";
import { readPayload } from "../cli/payload";
import { isSkBank, readSkBank, SKBANK_FORMAT, writeSkBank } from "../cli/skbank";
import { KIND, NAMES, PAGE, writeSkpk, type SkpkInput } from "../cli/skpk";

const dir = mkdtempSync(join(tmpdir(), "sk-elf-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));
let n = 0;
const fresh = (tag: string) => {
  const d = join(dir, `${tag}-${n++}`);
  mkdirSync(d, { recursive: true });
  return d;
};

function elfHeader(machine: number, cls = 2, data = 1): Uint8Array {
  const h = new Uint8Array(64);
  h.set([0x7f, 0x45, 0x4c, 0x46, cls, data, 1]);
  h[18] = machine & 0xff;
  h[19] = machine >> 8;
  return h;
}

function fakeElf(path: string, size = 5000): string {
  const bytes = new Uint8Array(size).map((_, i) => (i * 13 + 1) & 0xff);
  bytes.set(elfHeader(0x3e));
  writeFileSync(path, bytes);
  return path;
}

const enc = new TextEncoder();
const inputs = (tag: string): SkpkInput[] => [
  { name: NAMES.META, kind: KIND.META, data: enc.encode(JSON.stringify({ format: 1, name: tag })) },
  { name: NAMES.WINDOW, kind: KIND.WINDOW, data: enc.encode("{}") },
  { name: NAMES.SCRIPT, kind: KIND.SCRIPT, data: enc.encode(`console.log(${JSON.stringify(tag)})`) },
  { name: "assets/big.bin", kind: KIND.ASSET, data: new Uint8Array(70_000).map((_, i) => i * 7) },
];

describe("ELF sniffing", () => {
  test("64-bit little-endian x86_64 and aarch64; anything else is not a host", () => {
    expect(elfMachine(elfHeader(0x3e))).toBe("x86_64");
    expect(elfMachine(elfHeader(0xb7))).toBe("aarch64");
    expect(elfMachine(elfHeader(0x28))).toBe("machine 0x28");
    expect(elfMachine(elfHeader(0x3e, 1))).toBeNull();
    expect(elfMachine(elfHeader(0x3e, 2, 2))).toBeNull();
    expect(elfMachine(new Uint8Array([0x4d, 0x5a, 0, 0]))).toBeNull();
    expect(elfMachineOf(join(dir, "missing"))).toBeNull();
  });
});

describe("the trailer", () => {
  test("is u64 offset, u64 length, SKPKTAIL: the bytes the Rust reader's test pins", () => {
    expect(Buffer.from(trailer(4096, 1028)).toString("hex")).toBe(
      "0010000000000000" + "0404000000000000" + Buffer.from("SKPKTAIL").toString("hex"),
    );
  });

  test("names the payload only when it ends exactly at the trailer", () => {
    const file = new Uint8Array(4096 + 100 + TRAILER_SIZE);
    file.set(trailer(4096, 100), 4196);
    expect(appendedPayload(file, file.length)).toEqual({ offset: 4096, length: 100 });
    expect(appendedPayload(file, file.length + 1)).toBeNull();
    expect(appendedPayload(file.subarray(0, file.length - 1), file.length - 1)).toBeNull();
    expect(appendedPayload(new Uint8Array(8), 8)).toBeNull();
  });
});

describe("Mini script libraries", () => {
  test("each script has a separate .so with a name specific to its kind", () => {
    expect(scriptContainerName("worker", "_vn/fs/abcdef01/task.worker.js", "linux")).toBe("task.worker.image.so");
    expect(scriptContainerName("worklet", "_vn/fs/abcdef01/tone.js", "linux")).toBe("tone.worklet.image.so");
  });

  test.each([0, PAGE])("ELF64 ET_DYN with %i bytes after the executable segment", (tail) => {
    const image = new Uint8Array(2 * PAGE + tail);
    const header = new DataView(image.buffer);
    header.setUint32(32, image.length, true);
    header.setUint32(40, PAGE, true);
    header.setUint32(64, PAGE, true);
    const file = Buffer.from(elfScriptLibrary(image));
    expect(elfMachine(file)).toBe("x86_64");
    expect(file.readUInt16LE(16)).toBe(3);
    expect(file.readBigUInt64LE(24)).toBe(0n);
    const segments = Array.from({ length: file.readUInt16LE(56) }, (_, index) => {
      const start = Number(file.readBigUInt64LE(32)) + index * file.readUInt16LE(54);
      const word = (at: number) => Number(file.readBigUInt64LE(start + at));
      expect(word(8)).toBe(word(16));
      expect(word(32)).toBe(word(40));
      return [file.readUInt32LE(start), file.readUInt32LE(start + 4), word(8), word(32), word(48)];
    });
    expect(segments).toEqual([
      [1, 4, 0, 2 * PAGE, PAGE],
      [1, 5, 2 * PAGE, PAGE, PAGE],
      ...(tail ? [[1, 4, 3 * PAGE, tail, PAGE]] : []),
      [2, 4, 384, 96, 8],
      [0x6474e551, 6, 0, 0, 16],
    ]);
    expect(Array.from({ length: 6 }, (_, index) => file.readBigUInt64LE(384 + index * 16))).toEqual([
      4n,
      5n,
      6n,
      10n,
      11n,
      0n,
    ]);
    expect(file.subarray(PAGE).equals(image)).toBe(true);
    expect(() => elfScriptLibrary(image.subarray(1))).toThrow();
  });
});

describe("stamping", () => {
  test.each([1, 3])("ELF payload v%i isolates native code and SIMD pages from other entries", (format) => {
    const d = fresh("mini");
    const image = new Uint8Array(4 * PAGE);
    const header = new DataView(image.buffer);
    header.setBigUint64(32, BigInt(image.length), true);
    header.setBigUint64(40, BigInt(PAGE), true);
    header.setBigUint64(64, BigInt(PAGE), true);
    const kernels = new Uint8Array(PAGE - 2).fill(42);
    const files = [
      ...inputs("mini").filter((entry) => entry.kind !== KIND.SCRIPT),
      elfApplication(image),
      elfApplication(image, "sk/scripts/0000.image"),
      elfApplication(image, "sk/scripts/0001.image"),
      elfKernels(kernels),
    ];
    const elf = stampElf({
      host: fakeElf(join(d, "sk-app")),
      out: join(d, "app"),
      payload: (skew, baseOffset) => (format === 3 ? writeSkBank(files, { baseOffset }) : writeSkpk(files, { skew })),
    });
    const payload = readPayload(elf.payload);
    for (const name of [NAMES.NATIVE_IMAGE, "sk/scripts/0000.image", "sk/scripts/0001.image", "sk/kernels.image"]) {
      const entry = payload.find(KIND.NATIVE_IMAGE, name)!;
      expect((elf.payloadOffset + entry.start) % PAGE).toBe(0);
      expect(entry.len % PAGE).toBe(0);
      const bytes = Buffer.from(payload.bytes(entry));
      if (name === "sk/kernels.image") {
        expect(bytes.readUInt32LE(bytes.length - 4)).toBe(kernels.length);
        expect(bytes.subarray(0, kernels.length).equals(kernels)).toBe(true);
        expect(bytes.subarray(kernels.length, -4).every((b) => b === 0)).toBe(true);
      } else expect(bytes.equals(image)).toBe(true);
    }
    expect(() => elfApplication(image.subarray(1))).toThrow();
  });

  test("host verbatim, zero pad to a page, the payload with its data page-aligned, the trailer; executable", () => {
    const d = fresh("stamp");
    const host = fakeElf(join(d, "sk-app"));
    const out = join(d, "Hello");
    const r = stampElf({ host, out, payload: (skew) => writeSkpk(inputs("hello"), { skew }) });
    const file = new Uint8Array(readFileSync(out));
    expect(r.payloadOffset).toBe(8192);
    expect(r.machine).toBe("x86_64");
    expect(r.bytes).toBe(file.length);
    expect(file.subarray(0, 5000)).toEqual(new Uint8Array(readFileSync(host)));
    expect(file.subarray(5000, 8192).every((b) => b === 0)).toBe(true);

    const at = appendedPayloadOf(out)!;
    expect(at).toEqual({ offset: 8192, length: r.payloadBytes });
    const payload = file.subarray(at.offset, at.offset + at.length);
    expect(Buffer.from(payload).equals(r.payload)).toBe(true);
    const skpk = readPayload(payload);
    expect((at.offset + skpk.dataOffset) % PAGE).toBe(0);
    expect(r.dataAligned).toBe(true);
    expect(new TextDecoder().decode(skpk.bytes(skpk.find(KIND.SCRIPT, NAMES.SCRIPT)!))).toBe('console.log("hello")');
    if (process.platform !== "win32") expect(statSync(out).mode & 0o111).toBe(0o111);

    expect(isStamped(out)).toBe(true);
    expect(isStamped(host)).toBe(false);
  });

  test("a host already a page long gets no pad; a stamped exe or a non-ELF is refused", () => {
    const d = fresh("refuse");
    const host = fakeElf(join(d, "sk-app"), PAGE);
    const r = stampElf({ host, out: join(d, "a"), payload: (skew) => writeSkpk(inputs("a"), { skew }) });
    expect(r.payloadOffset).toBe(PAGE);
    expect(() => stampElf({ host: r.out, out: join(d, "b"), payload: () => r.payload })).toThrow();
    writeFileSync(join(d, "pe.exe"), new Uint8Array([0x4d, 0x5a, 0, 0, 0, 0, 0, 0]));
    expect(() => stampElf({ host: join(d, "pe.exe"), out: join(d, "c"), payload: () => r.payload })).toThrow();
  });

  test("the file offset of the appended SkBank aligns its ICU data to 64 KiB", () => {
    const d = fresh("bank");
    const host = process.platform === "linux" ? "/bin/true" : fakeElf(join(d, "sk-app"));
    const out = join(d, "Bank");
    const icu = { kind: KIND.ICU_DATA, name: "sk/icu/test.dat", alignLog2: 16, data: Uint8Array.of(8, 9, 10) };
    const files = [...inputs("bank"), icu];
    stampElf({ host, out, payload: (_, baseOffset) => writeSkBank(files, { baseOffset }) });
    const file = readFileSync(out);
    const at = appendedPayloadOf(out)!;
    const bank = readSkBank(file.subarray(at.offset, at.offset + at.length));
    const entry = bank.find(icu.kind, icu.name)!;
    expect((at.offset + bank.dataOffset) % PAGE).toBe(0);
    expect((at.offset + entry.start) % 2 ** icu.alignLog2).toBe(0);
    expect(file.subarray(at.offset + entry.start, at.offset + entry.start + entry.len).equals(icu.data)).toBe(true);
    if (process.platform === "linux") expect(Bun.spawnSync([out]).exitCode).toBe(0);
  });
});

describe("Linux hosts", () => {
  test("no .exe, the cache under XDG_CACHE_HOME or ~/.cache", () => {
    expect(parsePlatform("linux")).toBe("linux");
    expect(repoHostExe("R", hostsFor("linux", "x64"), "release")).toMatch(
      /x86_64-unknown-linux-gnu[\\/]release[\\/]sk-app$/,
    );
    const saved = process.env.XDG_CACHE_HOME;
    try {
      process.env.XDG_CACHE_HOME = join(dir, "xdg");
      expect(cachedHost("1.2.3", "standard", "linux")).toBe(
        join(dir, "xdg", "skathi", "hosts", "1.2.3", "standard", "sk-host"),
      );
      delete process.env.XDG_CACHE_HOME;
      expect(cachedHost("1.2.3", "standard", "linux")).toMatch(/\.cache[\\/]skathi[\\/]hosts[\\/]1\.2\.3/);
    } finally {
      if (saved === undefined) delete process.env.XDG_CACHE_HOME;
      else process.env.XDG_CACHE_HOME = saved;
    }
  });

  test("no icon warning: a Linux executable carries none", () => {
    const root = fresh("icon");
    writeFileSync(join(root, "main.ts"), "");
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "x", platforms: ["linux"] }));
    const c = loadAppConfig(root, { platform: "linux" });
    expect(c.warnings.join("\n")).not.toMatch(/icon/);
    expect(c.platforms).toEqual(["linux"]);
  });

  describe.skipIf(currentPlatform() === "linux")("from another OS", () => {
    test("the host must be named and be an ELF", () => {
      const d = fresh("cross");
      expect(() => resolveHost({ variant: "standard", platform: "linux" })).toThrow();
      writeFileSync(join(d, "sk-app.exe"), new Uint8Array([0x4d, 0x5a, 0, 0, 0, 0, 0, 0]));
      expect(() => resolveHost({ variant: "standard", platform: "linux", host: join(d, "sk-app.exe") })).toThrow();
      const trusted = resolveHost({ variant: "standard", platform: "linux", host: fakeElf(join(d, "sk-app")) });
      expect(trusted.unverified).toBeDefined();
    });

    test.each([false, true])(
      "cross-build selects the executable and pack formats with a v3 host.json present = %p",
      async (hasManifest) => {
        const root = fresh("e2e");
        mkdirSync(join(root, "src"));
        mkdirSync(join(root, "assets"));
        writeFileSync(join(root, "src", "main.ts"), "export const x = 1;\n");
        writeFileSync(join(root, "assets", "a.txt"), "hello");
        writeFileSync(join(root, "assets", "b.bin"), "bytes");
        writeFileSync(
          join(root, "sk.config.json"),
          JSON.stringify({
            name: "e2e",
            productName: "E2E Linux",
            version: "2.3.4",
            packs: [{ name: "text", match: ["**/*.txt"] }],
          }),
        );
        const hostDir = fresh("e2e-host");
        const host = fakeElf(join(hostDir, "sk-app"));
        if (hasManifest) {
          const { info } = crossHostInfo(host, "standard", "linux");
          writeFileSync(join(hostDir, "host.json"), JSON.stringify({ ...info, payloadFormat: SKBANK_FORMAT }));
        }
        const out = join(root, "dist");
        const r = await buildApp({ target: root, out, host, platform: "linux", log: () => {} });

        expect(r.platform).toBe("linux");
        expect(r.stamp).toBeNull();
        expect(r.bundle).toBeNull();
        expect(r.exe).toBe(join(out, "E2E Linux"));
        expect(r.elf!.dataAligned).toBe(true);
        expect(r.warnings.join("\n")).toMatch(hasManifest ? /described by/ : /cannot be run/);
        expect(r.warnings.join("\n")).not.toMatch(/icon/);

        const exe = new Uint8Array(readFileSync(r.exe!));
        const at = appendedPayloadOf(r.exe!)!;
        expect(Buffer.from(exe.subarray(at.offset, at.offset + at.length)).equals(readFileSync(r.skpk))).toBe(true);
        const embedded = exe.subarray(at.offset, at.offset + at.length);
        expect(isSkBank(embedded)).toBe(hasManifest);
        const payload = readPayload(embedded);
        const meta = JSON.parse(new TextDecoder().decode(payload.bytes(payload.find(KIND.META, NAMES.META)!)));
        const external = readFileSync(join(out, "text.skpk"));
        expect(isSkBank(external)).toBe(hasManifest);
        const pack = readPayload(external);
        expect(meta).toMatchObject({
          format: hasManifest ? SKBANK_FORMAT : 1,
          name: "e2e",
          version: "2.3.4",
          packs: [{ name: "text", file: "text.skpk", id: createHash("sha256").update(pack.index).digest("hex") }],
        });
        expect(payload.find(KIND.ASSET, "assets/b.bin")).toBeDefined();
        expect(payload.find(KIND.ASSET, "assets/a.txt")).toBeUndefined();
        expect(pack.find(KIND.ASSET, "assets/a.txt")).toBeDefined();
        expect(summary(r)).toMatch(/~\/\.local\/share\/e2e\/storage/);
      },
      120_000,
    );
  });
});
