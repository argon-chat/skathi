import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { compileNative, imageSymbols, repoSkAot } from "../aot/native";
import {
  canonicalTableReceipt,
  fileDigest,
  loadPin,
  TABLE_FILES,
  verifyCompilerInfo,
  verifyEngine,
  verifyFile,
  verifyTable,
} from "../../../scripts/aot/toolchain";

const pinPath = resolve(import.meta.dir, "../aot/toolchain.lock.json");
const pin = loadPin(pinPath);
function fixture(run: (root: string) => void | Promise<void>): Promise<void> {
  const root = mkdtempSync(join(tmpdir(), "sk-aot-pins-"));
  return Promise.resolve()
    .then(() => run(root))
    .finally(() => rmSync(root, { recursive: true, force: true }));
}
function info() {
  return {
    target: pin.target,
    frontend: pin.frontend.revision,
    engine: pin.engine.revision,
    tableId: pin.table.id,
    compileOptions: `x86_64;references=narrow;image=pic;threads=1;default-options@${pin.engine.revision}`,
  };
}

describe("native AOT build provenance", () => {
  const compiler = repoSkAot(resolve(import.meta.dir, "../../.."));
  test.skipIf(process.platform !== "linux" || !existsSync(compiler))(
    "Linux symbols use the original PIC code offsets and reject a mismatched stamp",
    () =>
      fixture(async (work) => {
        const inner = "例".repeat(300);
        const source = [
          `function ${inner}(n) { if (n > 1) throw Error("x"); return n; }`,
          `function outer(n) { return ${inner}(n + 1) + 1; }`,
          `Object.assign(globalThis, { ${inner}, outer });`,
        ].join("\n");
        const { image, sourceLineOffset = 0 } = await compileNative({ compiler, source, work });
        const symbols = await imageSymbols(compiler, work);
        if ("problem" in symbols) throw Error(symbols.problem);
        const rows = readFileSync(symbols.path, "utf8")
          .trimEnd()
          .split("\n")
          .map((row) => row.split("\t"));
        expect(
          rows.some(
            ([kind, , , line, , name]) => kind === "F" && name === inner && Number(line) === sourceLineOffset + 1,
          ),
        ).toBe(true);
        expect(
          rows.some(
            ([kind, , line, , name]) => kind === "C" && name === "outer" && Number(line) === sourceLineOffset + 2,
          ),
        ).toBe(true);
        const bytes = Buffer.from(image);
        const start = Number(bytes.readBigUInt64LE(40));
        const end = start + Number(bytes.readBigUInt64LE(48));
        expect(rows.every(([, offset]) => Number(offset) >= start && Number(offset) <= end)).toBe(true);
        bytes[8] = bytes[8]! ^ 1;
        writeFileSync(join(work, "app.image"), bytes);
        expect(await imageSymbols(compiler, work)).toHaveProperty("problem");
      }),
    60_000,
  );

  test("table receipt bytes are independent of checkout line endings", () => {
    const receipt = canonicalTableReceipt(pin.frontend.revision, pin.engine.revision);
    expect(Buffer.byteLength(receipt)).toBe(128);
    expect(receipt.split("\r\n")).toEqual([
      "redjs.aot-builtin-table.v1",
      `frontend=${pin.frontend.revision}`,
      `webkit=${pin.engine.revision}`,
      "",
    ]);
    expect(receipt.replaceAll("\r\n", "").includes("\n")).toBe(false);
  });

  test("official frontend and every native compatibility field are pinned", async () => {
    verifyCompilerInfo(info(), pin, "x86_64-windows");
    const apple = {
      ...info(),
      target: "aarch64-macos",
      compileOptions: `aarch64;os=macos;references=narrow;image=pic;threads=1;default-options@${pin.engine.revision}`,
    };
    verifyCompilerInfo(apple, pin, apple.target);
    const linux = {
      ...info(),
      target: "x86_64-linux",
      compileOptions: `x86_64;os=linux;references=narrow;image=pic;threads=1;default-options@${pin.engine.revision}`,
    };
    verifyCompilerInfo(linux, pin, linux.target);
    if (process.platform === "linux" && process.arch === "x64") verifyCompilerInfo(linux, pin);
    expect(() => verifyCompilerInfo({ ...linux, compileOptions: info().compileOptions }, pin, linux.target)).toThrow();
    expect(() => verifyCompilerInfo(linux, pin, "aarch64-linux")).toThrow();
    expect(() =>
      verifyCompilerInfo(
        { ...apple, compileOptions: apple.compileOptions.replace("narrow", "wide") },
        pin,
        apple.target,
      ),
    ).toThrow();
    for (const name of Object.keys(info()))
      expect(() => verifyCompilerInfo({ ...info(), [name]: "stale" }, pin, "x86_64-windows")).toThrow();
    await fixture((root) => {
      for (const change of [
        { frontend: { ...pin.frontend, sourceRepository: "https://example.com/bun.git" } },
        { frontend: { ...pin.frontend, revision: "main" } },
        { engine: { ...pin.engine, archiveSha256: "" } },
        { engine: { ...pin.engine, macosArm64ArchiveSha256: "" } },
        { engine: { ...pin.engine, linuxX64ArchiveSha256: "" } },
        { table: { ...pin.table, id: "not-a-digest" } },
        { target: "aarch64-macos" },
      ]) {
        const path = join(root, "pin.json");
        writeFileSync(path, JSON.stringify({ ...pin, ...change }));
        expect(() => loadPin(path)).toThrow();
      }
    });
  });
  test("streamed artifact verification rejects modified bytes", () =>
    fixture(async (root) => {
      const path = join(root, "artifact");
      const bytes = Buffer.alloc(200_003, 17);
      const expected = createHash("sha256").update(bytes).digest("hex");
      writeFileSync(path, bytes);
      expect(await fileDigest(path)).toBe(expected);
      await verifyFile(path, expected);
      bytes[190_000] = 99;
      writeFileSync(path, bytes);
      await expect(verifyFile(path, expected)).rejects.toThrow();
    }));
  test("engine archive and AOT-enabled installed headers must agree", () =>
    fixture((root) => {
      const redjs = join(root, "vendor/redjs");
      const webkit = join(root, "test-webkit");
      const headers = join(webkit, "include");
      mkdirSync(headers, { recursive: true });
      mkdirSync(join(redjs, "redjs"), { recursive: true });
      writeFileSync(
        join(redjs, "redjs", "pins.txt"),
        `webkit.version = ${pin.engine.revision}\nwebkit.sha256 = ${pin.engine.archiveSha256}\n` +
          `webkit.macos-arm64.sha256 = ${pin.engine.macosArm64ArchiveSha256}\n` +
          `webkit.linux-amd64.sha256 = ${pin.engine.linuxX64ArchiveSha256}\nwebkit.aot = 1\n`,
      );
      const configuration = join(headers, "cmakeconfig.h");
      writeFileSync(configuration, `// ${pin.engine.revision}\n#define ENABLE_AOT 1\n`);
      verifyEngine(root, pin, webkit);
      const stale = { ...pin, engine: { ...pin.engine, linuxX64ArchiveSha256: "0".repeat(64) } };
      expect(() => verifyEngine(root, stale, webkit)).toThrow();
      writeFileSync(configuration, `// ${pin.engine.revision}\n#define ENABLE_AOT 0\n`);
      expect(() => verifyEngine(root, pin, webkit)).toThrow();
      writeFileSync(configuration, "#define ENABLE_AOT 1\n");
      expect(() => verifyEngine(root, pin, webkit)).toThrow();
    }));
  test("table ID covers every generated native table and the exact engine wire schema", () =>
    fixture(async (root) => {
      const table = join(root, "table");
      const webkit = join(root, "test-webkit");
      const headers = join(webkit, "include/JavaScriptCore/aot");
      mkdirSync(table);
      mkdirSync(headers, { recursive: true });
      for (const name of TABLE_FILES)
        writeFileSync(
          join(table, name),
          name === ".redjs-aot-table"
            ? `frontend=${pin.frontend.revision}\nwebkit=${pin.engine.revision}\n`
            : `// fixed ${name}\n`,
        );
      const wire = join(headers, "AOTWire.cpp");
      writeFileSync(wire, "// schema v1\n");
      const dump = join(table, "aot_builtin_table.json");
      writeFileSync(dump, '{"entries":[]}\n');
      const hash = createHash("sha256");
      for (const name of TABLE_FILES) hash.update(name).update(readFileSync(join(table, name)));
      hash.update(readFileSync(wire));
      const expected = { ...pin, table: { id: hash.digest("hex"), dumpSha256: await fileDigest(dump) } };
      await verifyTable(table, root, expected, webkit);
      writeFileSync(wire, "// different schema\n");
      await expect(verifyTable(table, root, expected, webkit)).rejects.toThrow();
      writeFileSync(wire, "// schema v1\n");
      writeFileSync(dump, '{"entries":["changed"]}');
      await expect(verifyTable(table, root, expected, webkit)).rejects.toThrow();
    }));
});
