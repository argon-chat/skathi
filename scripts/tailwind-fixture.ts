import { createRequire } from "node:module";
import { join } from "node:path";
import {
  closeSync,
  openSync,
  unlinkSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  renameSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";

const app = join(import.meta.dir, "../apps/tailwind4");
const key = createHash("sha256")
  .update(readFileSync(join(app, "bun.lock")))
  .update(readFileSync(import.meta.path))
  .digest("hex");
const out = join(
  process.env.BUN_INSTALL_CACHE_DIR ?? join(homedir(), ".bun", "install", "cache"),
  "skathi-tailwind",
  key,
);
const complete = () => ["flat.css", "nested.css", "candidates.txt"].every((file) => existsSync(join(out, file)));
const base = join(out, "app");
const load = createRequire(join(base, "package.json"));
if (!complete()) {
  mkdirSync(out, { recursive: true });
  const lock = join(out, "install.lock");
  for (const deadline = Date.now() + 180000; ;) {
    try {
      closeSync(openSync(lock, "wx"));
      break;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST" || Date.now() > deadline) throw error;
      await Bun.sleep(100);
    }
  }
  try {
    if (!complete()) {
      mkdirSync(base, { recursive: true });
      for (const file of ["package.json", "bun.lock"]) copyFileSync(join(app, file), join(base, file));
      execFileSync(process.execPath, ["install", "--frozen-lockfile"], { cwd: base, stdio: ["ignore", 2, 2] });
      const tw = load("@tailwindcss/node") as Compiler;
      const css = '@import "tailwindcss";';
      const design = await tw.__unstable__loadDesignSystem(css, { base });
      const classes = design.getClassList().map(([name]) => name);
      const variants = new Set<string>();
      for (const { name, values, hasDash } of design.getVariants()) {
        variants.add(name);
        for (const value of values) variants.add(name + (hasDash ? "-" : "") + value);
      }
      for (const name of [...variants]) {
        for (const prefix of ["group", "peer", "not", "has", "in"]) variants.add(prefix + "-" + name);
      }
      for (const name of [
        "aria-[expanded=true]",
        "data-[state=open]",
        "nth-[2n+1]",
        "nth-last-2",
        "nth-of-type-2",
        "nth-last-of-type-2",
        "supports-[display:grid]",
        "min-[30rem]",
        "max-[80rem]",
      ])
        variants.add(name);
      const candidates = [...classes, ...Array.from(variants, (v) => v + ":opacity-50")];
      const compiler = await tw.compile(css, { base, onDependency() {} });
      const nested = compiler.build(candidates);
      function publish(name: string, css: string) {
        const tmp = join(out, name + "." + process.pid);
        writeFileSync(tmp, css);
        renameSync(tmp, join(out, name));
      }
      publish("nested.css", nested);
      publish("flat.css", tw.optimize(nested, { minify: false }).code);
      publish("candidates.txt", candidates.join("\n") + "\n");
    }
  } finally {
    unlinkSync(lock);
  }
}
type Compiler = {
  __unstable__loadDesignSystem(
    css: string,
    options: { base: string },
  ): Promise<{
    getClassList(): [string, unknown][];
    getVariants(): { name: string; values: string[]; hasDash: boolean }[];
  }>;
  compile(
    css: string,
    options: { base: string; onDependency(): void },
  ): Promise<{ build(candidates: string[]): string }>;
  optimize(css: string, options: { minify: boolean }): { code: string };
};
const tw = load("@tailwindcss/node") as Compiler;
if (process.argv.includes("--page")) {
  const page = readFileSync(join(app, "src/App.vue"), "utf8");
  const classes = Array.from(page.matchAll(/class="([^"]+)"/g), (m) => m[1]!.split(/\s+/)).flat();
  const compiler = await tw.compile(readFileSync(join(app, "src/app.css"), "utf8"), { base, onDependency() {} });
  const css = compiler.build(classes);
  console.log(process.argv.includes("--nested") ? css : tw.optimize(css, { minify: false }).code);
  process.exit(0);
}
console.log(out);
