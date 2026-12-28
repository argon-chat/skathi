import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { devHostExe } from "../src/dist";

/** The functions Windows has to find before the host starts, as `dll!name`. */
function imports(exe: string): string[] {
  const file = readFileSync(exe);
  const pe = file.readUInt32LE(0x3c);
  const sections = pe + 24 + file.readUInt16LE(pe + 20);
  const offset = (rva: number): number => {
    for (let i = 0; i < file.readUInt16LE(pe + 6); i++) {
      const at = sections + 40 * i;
      const start = file.readUInt32LE(at + 12);
      if (rva >= start && rva < start + file.readUInt32LE(at + 16)) return rva - start + file.readUInt32LE(at + 20);
    }
    throw new Error(`no section holds ${rva}`);
  };
  const text = (rva: number) => {
    const at = offset(rva);
    return file.toString("latin1", at, file.indexOf(0, at));
  };
  const found: string[] = [];
  for (let at = offset(file.readUInt32LE(pe + 24 + 120)); file.readUInt32LE(at + 12) !== 0; at += 20) {
    const dll = text(file.readUInt32LE(at + 12)).toLowerCase();
    for (let name = offset(file.readUInt32LE(at)); ; name += 8) {
      const value = file.readBigUInt64LE(name);
      if (value === 0n) break;
      found.push(`${dll}!${value >> 63n ? `#${value & 0xffffn}` : text(Number(value) + 2)}`);
    }
  }
  return found;
}

test.if(process.platform === "win32")("the host imports nothing that Windows 10 1809 may lack", async () => {
  const known = new Set(readFileSync(join(import.meta.dir, "../fixtures/windows-imports.txt"), "utf8").split(/\r?\n/));
  const added = [...new Set(imports(await devHostExe()))].filter((name) => !known.has(name)).sort();
  expect(
    added,
    "An app does not start where one of these is missing. Add the ones Windows 10 1809 (build 17763) has to " +
      "fixtures/windows-imports.txt, and look the others up at run time with GetProcAddress.",
  ).toEqual([]);
});
