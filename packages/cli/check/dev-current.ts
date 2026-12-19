import { relative, resolve, sep } from "node:path";
import type { Diagnostic } from "./schema";

/** Each file's findings as of its last pass: what sk dev hands the inspector's Issues panel. */
export class CurrentFindings {
  private readonly byFile = new Map<string, Diagnostic[]>();

  constructor(private readonly root: string) {}

  update(files: readonly string[], found: readonly Diagnostic[]): void {
    for (const file of files) this.byFile.set(relative(resolve(this.root), file).split(sep).join("/"), []);
    for (const d of found) {
      const list = this.byFile.get(d.file);
      if (list) list.push(d);
      else this.byFile.set(d.file, [d]);
    }
  }

  get all(): Diagnostic[] {
    return [...this.byFile.values()].flat();
  }
}
