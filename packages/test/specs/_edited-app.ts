import { expect } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { launch, REPO, WORK_DIR, type SkApp } from "../src/index";

export async function until<R>(what: string, probe: () => Promise<R>, more = () => ""): Promise<NonNullable<R>> {
  const end = Date.now() + 15_000;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}\n${more()}`);
    await Bun.sleep(25);
  }
}

/** An app of its own, whose files the tests edit while the builder of `sk dev` watches them. */
export class EditedApp {
  readonly dir: string;
  app!: SkApp;
  /** What the builder said. */
  built = "";
  #watcher: { kill(): void; exited: Promise<number> } | undefined;

  constructor(
    readonly name: string,
    readonly files: Record<string, string>,
  ) {
    mkdirSync(WORK_DIR, { recursive: true });
    this.dir = mkdtempSync(join(WORK_DIR, "edited-app-"));
    writeFileSync(join(this.dir, "sk.config.json"), JSON.stringify({ name }));
    for (const [file, text] of Object.entries(files)) this.write(file, text);
  }
  path(file: string): string {
    return join(this.dir, "src", file);
  }
  write(file: string, text: string): void {
    mkdirSync(dirname(this.path(file)), { recursive: true });
    writeFileSync(this.path(file), text);
  }
  read(file: string): string {
    return readFileSync(this.path(file), "utf8");
  }
  /** The line of a file, as it is now, that has `text`. */
  line(file: string, text: string): number {
    const at = this.read(file)
      .split("\n")
      .findIndex((line) => line.includes(text));
    expect(at).toBeGreaterThanOrEqual(0);
    return at + 1;
  }
  async start(): Promise<void> {
    const entry = relative(REPO, this.path("main.ts")).replaceAll("\\", "/");
    this.app = await launch({ app: entry, label: this.name, env: { SK_DEVTOOLS: "" } });
    const watcher = Bun.spawn(["bun", "--no-install", "build.ts", this.path("main.ts"), this.app.slotDir, "--watch"], {
      windowsHide: true,
      stdin: "ignore",
      cwd: join(REPO, "packages/cli"),
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, SK_OWNER_PID: String(process.pid) },
    });
    this.#watcher = watcher;
    const read = async (stream: ReadableStream<Uint8Array>): Promise<void> => {
      for await (const part of stream) this.built += new TextDecoder().decode(part);
    };
    void read(watcher.stdout);
    void read(watcher.stderr);
    await this.until("the builder", async () => this.built.includes("watching"));
  }
  async stop(): Promise<void> {
    this.#watcher?.kill();
    await this.#watcher?.exited;
    await this.app?.close();
    rmSync(this.dir, { recursive: true, force: true });
  }
  until<R>(what: string, probe: () => Promise<R>): Promise<NonNullable<R>> {
    return until(what, probe, () => this.built);
  }
  /** Not awaited: it ends with a pause. */
  click(selector: string): void {
    this.app
      .locator(selector)
      .click()
      .catch(() => {});
  }
}
