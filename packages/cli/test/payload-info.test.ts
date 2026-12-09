import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { trailer } from "../cli/elf";
import {
  defaultPayloadPath,
  formatView,
  loadPayload,
  PayloadInfoError,
  payloadMismatches,
  viewJson,
} from "../cli/payload-info";
import { paint } from "../cli/term";
import { writeSkBank } from "../cli/skbank";
import { KIND, writeSkpk } from "../cli/skpk";
import { GOLDEN_META, goldenInputs } from "./fixtures/golden-skpk";

const dir = mkdtempSync(join(tmpdir(), "sk-payload-info-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));
const GOLDEN = resolve(import.meta.dir, "fixtures/golden.skpk");

describe("sk payload", () => {
  test("view verifies every entry's checksum in both containers", () => {
    const frame = { paint: paint(false), unicode: true };
    for (const [name, bytes] of [
      ["skpk", writeSkpk(goldenInputs())],
      ["skbank", writeSkBank(goldenInputs())],
    ] as const) {
      const file = join(dir, `${name}-crc.skpk`);
      writeFileSync(file, bytes);
      expect(formatView(loadPayload(file), frame).corrupt).toBe(0);
      const entry = loadPayload(file).payload.entries.find((e) => e.kind === KIND.ASSET && e.len > 0)!;
      const damaged = Uint8Array.from(bytes);
      damaged[entry.start] = damaged[entry.start]! ^ 0xff;
      writeFileSync(file, damaged);
      expect(formatView(loadPayload(file), frame).corrupt).toBe(1);
      expect(viewJson(loadPayload(file)).corrupt).toBe(1);
    }
  });

  test("reads both containers' metadata and entries", () => {
    const skpk = loadPayload(GOLDEN).info;
    expect(skpk).toMatchObject({ source: "file", container: "skpk", format: 1, entries: goldenInputs().length });
    expect(skpk.meta.version).toBe(GOLDEN_META.version);
    expect(skpk.meta.skathi).toBe(GOLDEN_META.skathi);

    const bank = join(dir, "bank.skpk");
    writeFileSync(bank, writeSkBank(goldenInputs()));
    expect(loadPayload(bank).info).toMatchObject({ container: "skbank", format: 3, aot: false });
  });

  test("finds the payload appended to a Linux executable and inside a macOS bundle", () => {
    const payload = writeSkpk(goldenInputs());
    const head = new Uint8Array(4096).fill(0x7f);
    const elf = join(dir, "app");
    writeFileSync(elf, Buffer.concat([head, payload, trailer(head.length, payload.length)]));
    const appended = loadPayload(elf);
    expect(appended.info.source).toBe("appended");
    expect(appended.info.meta.version).toBe(GOLDEN_META.version);
    expect(appended.payload.entries.length).toBe(goldenInputs().length);

    const app = join(dir, "Golden.app");
    mkdirSync(join(app, "Contents", "MacOS"), { recursive: true });
    mkdirSync(join(app, "Contents", "Resources"), { recursive: true });
    writeFileSync(join(app, "Contents", "MacOS", "Golden"), head);
    writeFileSync(join(app, "Contents", "Resources", "app.skpk"), readFileSync(GOLDEN));
    expect(loadPayload(app).info.source).toBe("bundle");
    expect(loadPayload(join(app, "Contents", "MacOS", "Golden")).info.meta.name).toBe(GOLDEN_META.name);
  });

  test("an AOT image is reported", () => {
    const aot = join(dir, "aot.skpk");
    writeFileSync(
      aot,
      writeSkpk([...goldenInputs(), { name: "sk/app.image", kind: KIND.NATIVE_IMAGE, data: new Uint8Array(8) }]),
    );
    expect(loadPayload(aot).info.aot).toBe(true);
  });

  test("refuses files that are not app payloads", () => {
    const text = join(dir, "notes.txt");
    writeFileSync(text, "SKATHI");
    expect(() => loadPayload(text)).toThrow(PayloadInfoError);
    const pack = join(dir, "icu.skpk");
    writeFileSync(pack, writeSkpk([{ name: "sk/icu/icudt.dat", kind: KIND.ICU_DATA, data: new Uint8Array(16) }]));
    expect(() => loadPayload(pack)).toThrow(PayloadInfoError);
  });

  test("--expect-version and --workload compare the stored version and Skathi", () => {
    const { info } = loadPayload(GOLDEN);
    expect(payloadMismatches(info, { version: GOLDEN_META.version, skathi: GOLDEN_META.skathi })).toEqual([]);
    expect(payloadMismatches(info, { version: "9.9.9" })).toHaveLength(1);
    expect(payloadMismatches(info, { skathi: "9.9.9" })).toHaveLength(1);
  });

  test("without a file, the release payload wins over the debug one", () => {
    const root = join(dir, "app-root");
    for (const mode of ["debug", "release"]) {
      mkdirSync(join(root, "dist", mode, ".sk"), { recursive: true });
      writeFileSync(join(root, "dist", mode, ".sk", "app.skpk"), readFileSync(GOLDEN));
    }
    expect(defaultPayloadPath(root)).toBe(join(root, "dist", "release", ".sk", "app.skpk"));
    rmSync(join(root, "dist", "release"), { recursive: true });
    expect(defaultPayloadPath(root)).toBe(join(root, "dist", "debug", ".sk", "app.skpk"));
    expect(() => defaultPayloadPath(join(dir, "nowhere"))).toThrow(PayloadInfoError);
  });
});
