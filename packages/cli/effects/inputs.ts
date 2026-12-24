import { readText, sha256 } from "./common/text";
import type { CompilerFiles } from "./redslangc";

function digest(file: string): string | null {
  try {
    return sha256(readText(file));
  } catch {
    return null;
  }
}

/** A shader's disk inputs, including absent files that would change import resolution. */
export class ShaderInputs {
  readonly files = new Map<string, string | null>();
  private readonly before = new Map<string, string | null>();
  private verified = true;
  readonly unchanged: boolean;

  constructor(
    previous: ShaderInputs | undefined,
    private readonly visit?: (file: string) => void,
  ) {
    this.unchanged = previous?.verified ?? false;
    for (const [file, hash] of previous?.files ?? []) {
      visit?.(file);
      const current = digest(file);
      this.before.set(file, current);
      if (current !== hash) this.unchanged = false;
    }
  }

  private track({ dependencies, probed }: CompilerFiles): boolean {
    let retry = false;
    for (const path of [...dependencies, ...probed]) {
      if (this.files.has(path)) continue;
      if (this.before.has(path)) {
        this.files.set(path, this.before.get(path)!);
        continue;
      }
      this.visit?.(path);
      const hash = digest(path);
      this.files.set(path, hash);
      // A file first reported after the read may already have changed. A miss can be checked directly.
      if (dependencies.includes(path) || hash !== null) retry = true;
    }
    return retry;
  }

  async run<T extends CompilerFiles>(compile: () => Promise<T>): Promise<T> {
    const result = await compile();
    if (!this.track(result)) return result;
    const confirmed = await compile();
    // An edit during validation can introduce a second set of inputs.
    if (this.track(confirmed)) this.verified = false;
    return confirmed;
  }
}
