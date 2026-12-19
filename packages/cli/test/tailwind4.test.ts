import { afterAll, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileFindings } from "../check/css";
import type { CheckReport } from "../check/schema";
import { packageDir } from "../runtime-path";
import { installedV4, Tailwind4 } from "../tailwind4";

const scratch = mkdtempSync(join(tmpdir(), "sk-tailwind4-"));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));
const cli = join(import.meta.dir, "..");
const fixture = execFileSync(process.execPath, [join(cli, "../../scripts/tailwind-fixture.ts")], {
  encoding: "utf8",
}).trim();

function appWith(vite = false) {
  const app = mkdtempSync(join(scratch, "app-"));
  mkdirSync(join(app, "src"));
  writeFileSync(join(app, "sk.config.json"), "{}");
  writeFileSync(
    join(app, "package.json"),
    JSON.stringify({ name: "tw-app", type: "module", devDependencies: { tailwindcss: "^4" } }),
  );
  writeFileSync(join(app, "src/main.ts"), 'import "./app.css"; globalThis.document?.querySelector(".p-4");');
  writeFileSync(join(app, "src/app.css"), '@import "tailwindcss";');
  for (const name of ["tailwindcss", ...(vite ? ["@tailwindcss/vite", "vite"] : ["@tailwindcss/postcss"])]) {
    const link = join(app, "node_modules", name);
    mkdirSync(dirname(link), { recursive: true });
    symlinkSync(join(fixture, "app/node_modules", name), link, "junction");
  }
  if (vite)
    writeFileSync(join(app, "vite.config.mjs"), 'import tw from "@tailwindcss/vite"; export default {plugins:[tw()]};');
  return app;
}
function run(...args: string[]) {
  const result = Bun.spawnSync([process.execPath, join(cli, "cli/sk.ts"), ...args], { cwd: scratch });
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  return result.stdout.toString();
}
function devCss(app: string) {
  const dir = join(app, "dist/modules");
  return readdirSync(dir)
    .filter((name) => name.endsWith(".css.js"))
    .map((name) => readFileSync(join(dir, name), "utf8"))
    .join("");
}
test.each([false, true])(
  "dev rescans sources and build and check consume the entry (Vite %s)",
  async (vite) => {
    const app = appWith(vite);
    expect(installedV4(app)).toBe(true);
    const main = join(app, "src/main.ts");
    writeFileSync(main, 'import "./app.css"; console.log("p-4");');
    const child = Bun.spawn([process.execPath, join(cli, "build.ts"), main, join(app, "dist"), "--watch"], {
      cwd: cli,
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, SK_OWNER_PID: String(process.pid) },
    });
    let log = "";
    for (const stream of [child.stdout, child.stderr])
      void (async () => {
        for await (const chunk of stream) log += new TextDecoder().decode(chunk);
      })();
    async function until(marker: string) {
      for (const deadline = Date.now() + 30000; !log.includes(marker); await Bun.sleep(50)) {
        if (child.exitCode !== null || Date.now() > deadline) throw new Error(log);
      }
    }
    try {
      await until("watching");
      if (vite) {
        const assets = JSON.parse(readFileSync(join(app, "dist/vite/assets.json"), "utf8")) as { rebuild: boolean };
        expect(assets.rebuild).toBe(false);
      }
      expect(devCss(app)).toContain(".p-4");
      expect(devCss(app)).not.toContain(".p-7");
      writeFileSync(main, 'import "./app.css"; console.log("p-7");');
      await until("rev 2");
      expect(devCss(app)).toContain(".p-7");
      expect(devCss(app).includes(".p-4")).toBe(false);
    } finally {
      child.kill();
      await child.exited;
    }
    const out = join(scratch, vite ? "vite" : "bun");
    run("build", app, "--out", out, "--payload-only", "--no-sign");
    const report = JSON.parse(readFileSync(join(out, ".sk/styles.json"), "utf8")) as { compiledCss: string };
    expect(report.compiledCss).toContain(".p-7");
    const checked = JSON.parse(run("check", app, "--format", "json", "--no-deps")) as CheckReport;
    expect(checked.diagnostics.filter((d) => d.code === "SK0008")).toEqual([]);
    expect(checked.diagnostics.filter((d) => d.code === "SK4004")).toEqual([]);
    writeFileSync(join(app, "src/app.css"), ".app { color: red }");
    const noEntry = JSON.parse(run("check", app, "--format", "json", "--no-deps")) as CheckReport;
    expect(noEntry.diagnostics.filter((d) => d.code === "SK4004")).toHaveLength(1);
  },
  90000,
);

test("plugin and explicit sources are relative to the stylesheet", async () => {
  const app = appWith();
  mkdirSync(join(app, "shared"));
  writeFileSync(join(app, "shared/Badge.vue"), '<template><div class="p-9 badge"/></template>');
  writeFileSync(join(app, "src/x.js"), 'export default ({addUtilities}) => addUtilities({".badge": {opacity: ".45"}})');
  const file = join(app, "src/app.css");
  const styles = await new Tailwind4(app).process(
    '@import "tailwindcss" source(none); @plugin "./x.js"; @source "../shared";',
    file,
    {},
    new Map(),
    () => {},
  );
  expect(styles).toContain(".p-9");
  expect(styles).toContain(".badge");
  expect(styles).not.toContain(".p-4");
});

test("component references do not scan, and incremental scans track each owner", async () => {
  const app = appWith();
  const tw = new Tailwind4(app, undefined, true);
  const card = join(app, "src/Card.vue");
  const main = join(app, "src/main.ts");
  const sheet = () => tw.process('@import "tailwindcss";', join(app, "src/app.css"), {}, new Map(), () => {});
  await tw.process('@reference "./app.css"; .card { @apply p-5; }', card, {}, new Map(), () => {});
  writeFileSync(card, '<template><div class="p-4 p-7"/></template>');
  expect(await sheet()).toContain(".p-7");
  writeFileSync(card, '<template><div class="p-9"/></template>');
  tw.changed(card);
  const next = await sheet();
  expect(next).toContain(".p-9");
  expect(next).not.toContain(".p-7");
  expect(next).toContain(".p-4");
  writeFileSync(main, 'console.log("p-7")');
  tw.changed(main);
  const back = await sheet();
  expect(back).toContain(".p-7");
  expect(back).not.toContain(".p-4");
  rmSync(card);
  tw.changed(card);
  expect(await sheet()).not.toContain(".p-9");
});

test("aliases, imported assets and compiler dependencies", async () => {
  const app = appWith();
  mkdirSync(join(app, "theme"));
  const palette = join(app, "theme/colors.css");
  writeFileSync(palette, '.logo {background-image:url("./logo.png")}');
  writeFileSync(join(app, "theme/logo.png"), "logo");
  const assets = new Map<string, string>(),
    deps = new Set<string>();
  writeFileSync(join(app, "src/icon.png"), "icon");
  const css = await new Tailwind4(app).process(
    '@import "tailwindcss"; @import "palette"; .icon{background-image:url("./icon.png")}',
    join(app, "src/app.css"),
    { palette: "theme/colors.css" },
    assets,
    (f) => deps.add(f),
  );
  expect(css).toContain(".logo");
  expect(deps.has(palette)).toBe(true);
  expect([...assets.values()]).toContain(join(app, "theme/logo.png"));
  expect([...assets.values()]).toContain(join(app, "src/icon.png"));
});

test.each(["vue", "svelte"])(
  "component styles reference the app theme in %s",
  (kind) => {
    const app = appWith();
    symlinkSync(packageDir(kind, cli)!, join(app, "node_modules", kind), "junction");
    const component = kind === "vue" ? "<template><div class='card'/></template>" : "<div class='card'></div>";
    writeFileSync(
      join(app, "src/Card." + kind),
      component + '<style>@reference "./app.css"; .card { @apply p-5; }</style>',
    );
    const main = join(app, "src/main.ts");
    writeFileSync(main, 'import "./app.css"; import Card from "./Card.' + kind + '"; console.log(Card);');
    const result = Bun.spawnSync([process.execPath, join(cli, "build.ts"), main, join(app, "dist")], { cwd: cli });
    expect(result.exitCode, result.stderr.toString()).toBe(0);
    const dir = join(app, "dist/modules");
    const compiled = readFileSync(
      join(
        dir,
        readdirSync(dir).find((name) => name.endsWith(kind + ".js"))!,
      ),
      "utf8",
    );
    expect(compiled).toContain("padding:");
    expect(compiled).not.toContain("@apply");
  },
  30000,
);

test("advisories point to the unsupported utilities in an app", () => {
  const classes = [
    "contrast-125",
    "sm:float-left",
    "clear-both",
    "columns-2",
    "table-auto",
    "resize-x",
    "mix-blend-lighten",
    "bg-blend-normal",
    "rtl:px-2",
    "rotate-x-45",
  ];
  const source = '<template><main class="' + classes.join(" ") + ' blur-sm drop-shadow-md p-4"/></template>';
  const found = fileFindings("App.vue", source, true);
  expect(found.map((f) => source.slice(f.range.start.character, f.range.end.character))).toEqual(classes);
  expect(fileFindings("App.vue", source, false)).toEqual([]);
});
