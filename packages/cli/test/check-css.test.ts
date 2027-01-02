import { afterAll, describe, expect, test } from "bun:test";
import { appendFileSync, cpSync, mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCheck } from "../check";
import { Packages } from "../check/packages";
import { cssFindings, fileFindings } from "../check/css";
import type { CheckReport } from "../check/schema";
import { buildApp } from "../cli/build-app";
import { packageDir } from "../runtime-path";
import { analyzeCss, CSS_APP } from "./check-fixtures";

const scratch: string[] = [];
const watchers: Bun.Subprocess[] = [];
afterAll(async () => {
  for (const w of watchers) w.kill();
  await Promise.all(watchers.map((w) => w.exited));
  for (const dir of scratch) rmSync(dir, { recursive: true, force: true });
});
const tempDir = (prefix: string) => {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  scratch.push(dir);
  return dir;
};

let cached: CheckReport | undefined;
const report = () => (cached ??= analyzeCss());

/** CSS diagnostics of one file as `line:column:code`, one-based. */
const css = (r: CheckReport, file: string) =>
  r.diagnostics
    .filter((d) => d.file === file && d.code.startsWith("SK4"))
    .map((d) => `${d.range.start.line + 1}:${d.range.start.character + 1}:${d.code}`);

describe("CSS the engine does not apply (SK4xxx)", () => {
  test("unsupported properties, values, selectors and at-rules in a stylesheet", () => {
    expect(css(report(), "src/main.css")).toEqual(["3:3:SK4001", "6:1:SK4004"]);
    expect(css(report(), "src/more.css")).toEqual(["1:1:SK4003"]);
    expect(css(report(), "index.html")).toEqual(["5:7:SK4004"]);
  });

  test("component styles and style attributes are reported at their place in the file", () => {
    expect(css(report(), "src/App.vue")).toEqual(["6:40:SK4001", "13:3:SK4002"]);
    expect(css(report(), "src/Widget.svelte")).toEqual(["5:11:SK4001", "9:5:SK4002"]);
  });

  test("supported CSS, defaults, var() and @supports fallbacks are not reported", () => {
    expect(css(report(), "src/fine.css")).toEqual([]);
  });

  test("only emitted Tailwind classes outside the app's selectors are utilities", () => {
    const names =
      "contrast-item contrast-grid resize-handle table-row-actions float-panel columns-header contrast-50 hover:resize-x resize-none contrast-[1.2]";
    const text = '<template><div class="' + names + '"/></template><style scoped>.resize-none {color:red}</style>';
    const root = process.cwd();
    const file = join(root, "View.vue");
    const tokens = (found: ReturnType<typeof fileFindings>) =>
      found.filter((f) => f.code === "SK4002").map((f) => text.slice(f.range.start.character, f.range.end.character));
    expect(tokens(fileFindings(file, text, true))).toEqual(["contrast-50", "hover:resize-x", "contrast-[1.2]"]);
    expect(
      tokens(
        cssFindings({
          packages: new Packages(root),
          deps: true,
          tailwind: true,
          sources: [
            { file, text },
            { file: join(root, "main.css"), text: ".contrast-50 { color: red }" },
          ],
          compiled: {
            entry: join(root, "main.ts"),
            css: String.raw`.hover\:resize-x:hover, .resize-none, .contrast-50 {color:red}`,
          },
        }),
      ),
    ).toEqual(["hover:resize-x"]);
  });

  test("source-only checks recognize perspective origins and translate-z lengths", () => {
    const expected = [
      "perspective-origin-top-left",
      "perspective-origin-center",
      "perspective-origin-[33%_66%]",
      "translate-z-1/2",
      "-translate-z-px",
      "hover:translate-z-full",
    ];
    const text =
      '<div class="' + expected.join(" ") + ' perspective-origin-widget translate-z-item translate-z-1/0"></div>';
    const found = fileFindings("view.html", text, true);
    expect(found.map((f) => [f.code, text.slice(f.range.start.character, f.range.end.character)])).toEqual(
      expected.map((name) => ["SK4002", name]),
    );
  });

  test("scanner log prefixes are silent only in the compiled Tailwind sheet", () => {
    const css = String.raw`.\[mcp\:debug\] {mcp:debug} .\[js\:error\] {js:error} .x {float:left}`;
    expect(fileFindings("sheet.css", css, "compiled").map((f) => f.code)).toEqual(["SK4001"]);
    expect(fileFindings("sheet.css", css, false).map((f) => f.code)).toEqual(["SK4001", "SK4001", "SK4001"]);
    const root = process.cwd();
    const file = join(root, "author.css");
    const entry = join(root, "main.ts");
    expect(
      cssFindings({
        packages: new Packages(root),
        deps: true,
        tailwind: true,
        sources: [{ file, text: ".x {mcp:debug}" }],
        compiled: { entry, css },
      }).map((f) => [f.file, f.code]),
    ).toEqual([
      [file, "SK4001"],
      [entry, "SK4001"],
    ]);
  });

  test("only the compiled Tailwind preflight resets are silent", () => {
    const reset = `@layer base {
      *, :after, :before, ::backdrop { box-sizing: border-box }
      table { border-collapse: collapse }
      sub, sup { position: relative }
      textarea { resize: vertical }
      html, :host { -webkit-font-smoothing: antialiased; transform-style: flat }
      ::-webkit-datetime-edit { display: inline-flex }
    }`;
    const author = ".editor { resize: vertical } table { border-collapse: collapse }";
    const codes = (css: string, emitted: boolean | "compiled") =>
      fileFindings("sheet.css", css, emitted).map((f) => f.code);
    expect(codes(reset, "compiled")).toEqual([]);
    expect(codes(reset, true)).toContain("SK4008");
    expect(codes(reset + author, "compiled")).toEqual(codes(author, false));
    expect(codes(`@layer base { ${author} }`, "compiled")).toEqual(["SK4002", "SK4001"]);
  });

  test("a value is refused only as the catalog refuses it", () => {
    const code = (property: string, value: string) =>
      fileFindings("sample.css", `.box { ${property}: ${value} }`, false)[0]?.code ?? null;
    expect(code("transform", "translateX(1px) rotateY(3deg)")).toBe("SK4002");
    expect(code("transform", "translate3d(0, 0, 0) scale(2)")).toBeNull();
    expect(code("-webkit-backdrop-filter", "contrast(2) blur(8px)")).toBe("SK4002");
    expect(code("backdrop-filter", "saturate(180%) blur(8px)")).toBeNull();
    expect(code("filter", "url(#shadow)")).toBeNull();
    for (const property of ["filter", "backdrop-filter"])
      expect(code(property, "grayscale(1) blur(2px) brightness(150%)")).toBeNull();
    expect(code("filter", "drop-shadow(0 1px 2px red)")).toBe("SK4006");
    expect(code("width", "FIT-CONTENT")).toBeNull();
    expect(code("display", "grid-lanes")).toBeNull();
    expect(code("display", "block grid-lanes")).toBeNull();
    expect(code("display", "inline grid-lanes")).toBeNull();
    expect(code("grid-template-columns", "repeat(auto-fill, auto)")).toBe("SK4002");
    expect(code("display", "inline-grid-lanes")).toBeNull();
    expect(code("grid-lanes-direction", "row")).toBeNull();
    expect(code("fit-tolerance", "5%")).toBeNull();
    expect(code("order", "calc(12 * -1)")).toBeNull();
    expect(code("grid-column-end", "calc(1 * -1)")).toBeNull();
    expect(code("z-index", "calc(10 * -1)")).toBeNull();
    expect(code("-webkit-text-decoration-color", "red")).toBeNull();
    expect(code("float", "--side(left)")).toBe("SK4001");
    expect(code("float", "inherit")).toBeNull();
    expect(code("-webkit-text-size-adjust", "100%")).toBeNull();
    expect(code("-moz-appearance", "none")).toBeNull();
    expect(code("font-smoothing", "antialiased")).toBeNull();
    expect(code("-webkit-font-smoothing", "antialiased")).toBe("SK4008");
    expect(code("color", "color(srgb-linear 4 4 4)")).toBeNull();
    expect(code("color", "color(display-p3 2 2 2)")).toBe("SK4009");
    expect(code("fill", "color(srgb-linear 2 2 2)")).toBe("SK4009");
    expect(code("background-image", 'url("color(display-p3 2 2 2).png")')).toBeNull();
    expect(code("color", "color-mix(in srgb-linear, color(srgb-linear 4 4 4), black)")).toBeNull();
    expect(code("color", "color-mix(in oklab, color(srgb 2 2 2), black)")).toBe("SK4009");
    expect(code("font-smoothing", "none")).toBe("SK4002");
    expect(code("line-metrics", "snapped")).toBeNull();
    expect(code("line-leading", "above")).toBeNull();
    expect(code("line-leading", "center")).toBe("SK4002");
    expect(code("font-size-adjust", "from-font")).toBeNull();
    expect(code("font-size-adjust", "cap-height 0.7")).toBeNull();
    expect(code("font-size-adjust", "ic-height 1")).toBe("SK4002");
    expect(code("height", "1lh")).toBeNull();
    expect(code("-webkit-line-clamp", "unset")).toBeNull();
    expect(code("line-clamp", "none")).toBeNull();
    expect(code("line-clamp", "0")).toBe("SK4002");
  });

  test("content-sized fields and metric-based block trimming use the native CSS grammar", () => {
    const checks = (css: string) => fileFindings("fields.css", css, false).map((d) => d.code);
    expect(checks("textarea { field-sizing: content } p { text-box: trim-both cap alphabetic }")).toEqual([]);
    expect(checks("p { text-box-edge: ideographic } input { field-sizing: auto }")).toEqual(["SK4002", "SK4002"]);
  });

  test("starting styles, discrete transitions and sibling functions reach the native CSS parser", () => {
    const checks = (css: string) => fileFindings("motion.css", css, false).map((d) => d.code);
    expect(
      checks(`
      .toast {
        transition: opacity 150ms, display 150ms allow-discrete;
        transition-behavior: normal, allow-discrete;
        transition-delay: calc(sibling-index() * 40ms);
        rotate: calc(360deg / sibling-count() * sibling-index());
        @starting-style { opacity: 0; }
      }
      @starting-style { .dialog { opacity: 0; translate: 0 6px; } }
    `),
    ).toEqual([]);
    expect(checks(".toast { transition-behavior: auto; opacity: sibling-index(2) }")).toEqual(["SK4002", "SK4002"]);
  });

  test("plus-lighter blends view transition snapshots", () => {
    const check = (selector: string, value = "plus-lighter") =>
      fileFindings("fade.css", `${selector} { mix-blend-mode: ${value} }`, false).map((d) => d.code);
    expect(check("::view-transition-old(card), ::view-transition-new(card)")).toEqual([]);
    expect(check("::view-transition-group(card)")).toEqual(["SK4006"]);
    expect(check(".card, ::view-transition-old(card)")).toEqual(["SK4006"]);
    expect(check(".card", "normal")).toEqual([]);
    expect(check(".card", "multiply")).toEqual(["SK4002"]);
  });

  test("@container: only queries the engine cannot evaluate", () => {
    const containerProblem = (prelude: string) =>
      fileFindings("layout.css", `@container ${prelude} { p { color: red } }`, false)[0] ?? null;
    expect(containerProblem("card (width >= 24rem) and style(--mode: 50%)")).toBeNull();
    expect(containerProblem("(orientation: portrait) or (min-height: 10em)")).toBeNull();
    expect(containerProblem("scroll-state(stuck: top)")).not.toBeNull();
    expect(containerProblem("style(color: red)")).not.toBeNull();
    expect(containerProblem("(min-width: 50%)")).not.toBeNull();
  });

  test("selectors: only what the matcher cannot answer", () => {
    const count = (selector: string) => fileFindings("selector.css", `${selector} { color: red }`, false).length;
    expect(count(".a:not(:hover)")).toBe(0);
    expect(count(".peer:hover ~ .tab, .tab:is(:where(.group):focus *), :is(.a, :unknown)")).toBe(0);
    expect(count("input:required:read-write, details:open::details-content, li::marker")).toBe(0);
    expect(count(':root:lang(hy) .title, p:lang(en, "fr-CA", "*-Latn")')).toBe(0);
    expect(count('article:has(p:lang(""))')).toBe(0);
    expect(count("li:nth-child(2 of .x)")).toBe(1);
    expect(count("input:-webkit-autofill")).toBe(0);
    expect(count("p::first-line, p:first-letter")).toBe(2);
    expect(count(".a:hover:not(.b), .c:is(.d) .e:focus-within")).toBe(0);
    expect(count('[data-state="open"]:hover, .peer-open\\:block, input::-moz-placeholder')).toBe(0);
  });

  test("check.allow suppresses by glob and by package name", () => {
    expect(css(report(), "src/legacy/old.css")).toEqual([]);
    expect(report().diagnostics.some((d) => d.package?.name === "quiet-ui")).toBe(false);
    const unfiltered = analyzeCss({ allow: new Map() });
    expect(css(unfiltered, "src/legacy/old.css")).toEqual(["2:3:SK4001"]);
    expect(unfiltered.diagnostics.filter((d) => d.package?.name === "quiet-ui").map((d) => d.code)).toEqual(["SK4005"]);
  });

  test("a dependency's CSS is one SK4005 per package, and nothing without deps", () => {
    const fancy = report().diagnostics.filter((d) => d.package?.name === "fancy-ui");
    expect(fancy.map((d) => d.code)).toEqual(["SK4005"]);
    expect(fancy[0]!.related.map((r) => r.range.start.line + 1)).toEqual([2]);
    expect(analyzeCss({ deps: false }).diagnostics.filter((d) => d.package)).toEqual([]);
  });

  test("sk check finds the CSS the build includes: imports, @imports and index.html", async () => {
    const r = await runCheck({ target: CSS_APP, toolVersion: "test" });
    const files = new Set(r.diagnostics.filter((d) => d.code.startsWith("SK4")).map((d) => d.file));
    expect([...files].sort()).toEqual([
      "index.html",
      "node_modules/fancy-ui/style.css",
      "src/App.vue",
      "src/compat.css",
      "src/main.css",
      "src/more.css",
    ]);
  }, 60_000);

  test("reported patterns point to their source declaration or selector", () => {
    expect(css(report(), "src/compat.css")).toEqual([
      "17:3:SK4002",
      "23:3:SK4006",
      "26:3:SK4006",
      "35:3:SK4008",
      "38:3:SK4009",
    ]);
  });

  test("source ranges in static Svelte SVG styles count UTF-16 code units", () => {
    const source = '<p>🌷</p><svg><stop style="float: left"/></svg>';
    const [stop] = fileFindings("Logo.svelte", source, false);
    expect(stop?.code).toBe("SK4001");
    expect(stop?.range.start.character).toBe(source.indexOf("float"));
  });

  test("the conditional advisories respect explicit paint", () => {
    const source =
      ".card { filter: drop-shadow(0 1px 2px black); background: red } svg { filter: drop-shadow(0 1px 2px black) }";
    expect(fileFindings("explicit.css", source, false)).toEqual([]);
    expect(fileFindings("Icon.svelte", '<svg style="filter:drop-shadow(0 1px 2px black)"/>', false)).toEqual([]);
  });

  test("Svelte global and Vue scoped selectors are checked as the framework emits them", () => {
    expect(fileFindings("Card.svelte", "<style>:global(.card:hover) .title { color: red }</style>", false)).toEqual([]);
    expect(fileFindings("Card.vue", "<style scoped>.card :deep(.title) { color: red }</style>", false)).toEqual([]);
    expect(fileFindings("Card.svelte", "<style>:global(.card:lang(en)) { color: red }</style>", false)).toEqual([]);
    expect(
      fileFindings("Card.svelte", "<style>:global(dialog:modal) { color: red }</style>", false).map((d) => d.code),
    ).toEqual(["SK4003"]);
  });
});

describe("CSS warnings in sk build and sk dev", () => {
  test("sk build warns about the CSS it bundles, keeps check.allow, and succeeds", async () => {
    const lines: string[] = [];
    const result = await buildApp({
      target: CSS_APP,
      out: tempDir("sk-css-build-"),
      payloadOnly: true,
      log: (l) => lines.push(l),
    });
    expect(result.skpk).toBeTruthy();
    const warned = lines.filter((l) => /^warning: \S+:\d+:\d+ SK4/.test(l));
    expect(warned).toContain(
      "warning: src/main.css:3:3 SK4001 `float` is not supported: this declaration has no effect",
    );
    expect(warned.filter((l) => l.includes(" SK4005 ")).map((l) => l.split(":")[1]!.trim())).toEqual([
      "node_modules/fancy-ui/style.css",
    ]);
    expect(warned.some((l) => l.includes("src/legacy/old.css"))).toBe(false);
  }, 60_000);

  test("sk dev reports a changed file's new warning once", async () => {
    const app = tempDir("sk-css-dev-");
    cpSync(CSS_APP, app, { recursive: true });
    rmSync(join(app, "src/Widget.svelte"));
    symlinkSync(packageDir("vue", import.meta.dir)!, join(app, "node_modules/vue"), "junction");
    const proc = Bun.spawn(
      [process.execPath, join(import.meta.dir, "../build.ts"), join(app, "src/main.ts"), join(app, "dist"), "--watch"],
      {
        cwd: join(import.meta.dir, ".."),
        stdout: "pipe",
        stderr: "pipe",
        env: { ...process.env, NO_COLOR: "1", SK_OWNER_PID: String(process.pid) },
      },
    );
    watchers.push(proc);
    let out = "";
    void (async () => {
      const decoder = new TextDecoder();
      for await (const chunk of proc.stdout) out += decoder.decode(chunk);
    })();
    void (async () => {
      const decoder = new TextDecoder();
      for await (const chunk of proc.stderr) out += decoder.decode(chunk);
    })();
    const until = async (what: string) => {
      for (const deadline = Date.now() + 30_000; !out.includes(what); await Bun.sleep(50))
        if (Date.now() > deadline) throw new Error(`no "${what}" in:\n${out}`);
    };
    const count = (what: string) => out.split(what).length - 1;
    await until("watching");
    expect(count("src/main.css:3:3 SK4001")).toBe(1);

    appendFileSync(join(app, "src/fine.css"), ".added {\n  float: right;\n}\n");
    await until("rev 2");
    await until("src/fine.css:74:3 SK4001");
    appendFileSync(join(app, "src/fine.css"), ".again {\n  color: red;\n}\n");
    await until("rev 3");
    appendFileSync(join(app, "src/main.css"), ".more {\n  color: blue;\n}\n");
    await until("rev 4");
    await Bun.sleep(200);
    expect(count("src/fine.css:74:3 SK4001")).toBe(1);
    expect(count("src/main.css:3:3 SK4001")).toBe(1);
  }, 90_000);
});
