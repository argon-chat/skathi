// A linked executable as an image: addresses, its unwind records and its relocations.

import { Pe, type SectionHeader } from "../image-sections";

const DIRECTORY_EXPORT = 0;
const DIRECTORY_EXCEPTION = 3;
const DIRECTORY_RELOCATION = 5;
export const DIRECTORIES = { exception: DIRECTORY_EXCEPTION, relocation: DIRECTORY_RELOCATION, debug: 6 } as const;

export interface UnwindRecord {
  start: number;
  end: number;
  /** The address of its UNWIND_INFO. */
  info: number;
}

export class ImagePe extends Pe {
  readonly list: SectionHeader[] = this.sections();

  get entry(): number {
    return this.u32(this.optional + 16);
  }

  get base(): bigint {
    return this.view.getBigUint64(this.optional + 24, true);
  }

  /** Where the file keeps the byte at `rva`; null for memory the file has no bytes for. */
  offset(rva: number): number | null {
    for (const s of this.list) {
      if (rva >= s.virtualAddress && rva < s.virtualAddress + s.rawSize) return s.rawOffset + rva - s.virtualAddress;
    }
    return null;
  }

  directoryBytes(index: number): { address: number; at: number; size: number } | null {
    const directory = this.directory(index);
    if (!directory?.size) return null;
    const at = this.offset(directory.address);
    if (at === null) throw new Error(`the PE file's directory ${index} lies outside its sections`);
    return { address: directory.address, at, size: directory.size };
  }

  exports(): number[] {
    const table = this.directoryBytes(DIRECTORY_EXPORT);
    if (!table) return [];
    const functions = this.offset(this.u32(table.at + 28));
    if (functions === null) throw new Error("the PE file's export table lies outside its sections");
    return Array.from({ length: this.u32(table.at + 20) }, (_, i) => this.u32(functions + 4 * i)).filter(Boolean);
  }

  unwindRecords(): UnwindRecord[] {
    const table = this.directoryBytes(DIRECTORY_EXCEPTION);
    const records: UnwindRecord[] = [];
    if (!table) return records;
    for (let at = table.at; at + 12 <= table.at + table.size; at += 12) {
      const start = this.u32(at);
      if (start) records.push({ start, end: this.u32(at + 4), info: this.u32(at + 8) });
    }
    return records;
  }
}

export const imagePe = (bytes: Uint8Array): ImagePe => new ImagePe(bytes);
