import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import timings from "../../benches/intrinsics/results/skathi-0-13.json";
import { entries } from "../src/data/css/entries";
import type { SearchData } from "../src/lib/search";

const dist = fileURLToPath(new URL("../dist/", import.meta.url));
const read = (path: string): string => readFileSync(join(dist, path), "utf8");
const pages = ["introduction", "quick-start", "concepts", "css", "web-platform", "std", "shaders", "authoring"];
const pagePath = (id: string): string => `${id}/index.html`;

describe("built documentation (run bun run build first)", () => {
  test("renders every page to HTML and exports the source to agents", () => {
    const index = read("llms.txt");
    const full = read("llms-full.txt");
    for (const id of pages) {
      const html = read(pagePath(id));
      const markdown = read(`${id}.md`);
      expect(html).toContain('<html lang="en"');
      expect([...html.matchAll(/<h1\b/g)]).toHaveLength(1);
      expect(html).toContain(`href="/${id}.md"`);
      expect(markdown).toMatch(/^# /);
      expect(index).toContain(`/${id}.md`);
      expect(full).toContain(markdown.trim());
    }
  });

  test("highlights each requested language with real syntax tokens", () => {
    const html = read("authoring/index.html");
    for (const language of ["slang", "js", "ts", "rust"]) {
      const block = [...html.matchAll(/<pre\b([^>]*)>([\s\S]*?)<\/pre>/g)].find((match) =>
        match[1]?.includes(`data-language="${language}"`),
      );
      expect(block).toBeDefined();
      expect(block?.[2]).toContain("--shiki-dark:");
      expect(block?.[2]).toContain("--shiki-light:");
    }
    expect(html).toContain("astro-island");
    expect(html).toContain("CounterDemo");
  });

  test("rewrites the original relative Markdown links for HTML navigation", () => {
    const html = read("web-platform/index.html");
    expect(html).toContain('href="/css/">CSS coverage</a>');
    expect(html).not.toContain('href="css.md"');
    expect(read("web-platform.md")).toContain("[CSS coverage](css.md)");
  });

  test("provides metadata, an accurate sitemap, and the search index", () => {
    const sitemap = read("sitemap-0.xml");
    const home = read("index.html");
    const canonical = /<link rel="canonical" href="([^"]+)"/.exec(home)?.[1];
    expect(canonical).toBeDefined();
    const origin = new URL(canonical ?? "http://localhost:4321/").origin;
    for (const id of pages) {
      expect(sitemap).toContain(`<loc>${origin}/${id}/</loc>`);
      expect(read(pagePath(id))).toContain("application/ld+json");
      expect(read(pagePath(id))).toContain('property="og:image"');
    }
    expect(sitemap).toContain(`<loc>${origin}/</loc>`);
    expect(home).toContain('property="og:image"');
    expect(sitemap).not.toContain("404");
    expect(read("robots.txt")).toContain(`${origin}/sitemap-index.xml`);
    expect(read("llms.txt")).toContain(`${origin}/introduction.md`);
    expect(existsSync(join(dist, "social.png"))).toBe(true);
    expect(read("404.html")).toContain('name="robots" content="noindex"');
  });

  test("distinguishes CSS properties from media queries in search and in the Markdown reference", () => {
    const index = JSON.parse(read("search-index.json")) as SearchData;
    const titles = new Map(index.records.map(([, title, , url]) => [url, title]));
    const names = new Set<string>();
    for (const entry of entries) {
      expect(names.has(entry.name), entry.name).toBe(false);
      names.add(entry.name);
      if (entry.kind !== "media-feature") continue;
      expect(titles.get(`/css/${entry.slug}/`)).toBe(entry.name);
      expect(read(`css/${entry.slug}.md`).split("\n")[0]).toBe(`# ${entry.name}`);
    }
    expect(titles.get("/css/aspect-ratio/")).toBe("aspect-ratio");
    expect(titles.get("/css/media-aspect-ratio/")).toBe("@media (aspect-ratio)");
    expect(read("css/aspect-ratio.md")).toContain("Status in Skathi: Supported since 0.2.0");
  });

  test("a CSS entry with a working value has an available status", () => {
    for (const entry of entries) {
      if (entry.values?.some((v) => !v.defaultOnly && (v.status === "supported" || v.status === "partial"))) {
        expect(["supported", "partial"], entry.name).toContain(entry.status);
      }
    }
  });

  test("devtools screenshots have descriptions in the Markdown exports", () => {
    const markdown = read("devtools/overview.md");
    expect(markdown).not.toContain("<Shot");
    expect(markdown).toContain("Showcase highlights the Count up button");
  });

  test("Markdown exports print a page's charts as tables", () => {
    for (const page of ["comparison", "guides/memory", "embedding/shipping"]) {
      expect(read(`${page}.md`)).not.toContain("<BarChart");
    }
    expect(read("guides/memory.md").match(/^# Memory use$/gm)).toHaveLength(1);
    expect(read("comparison.md")).toContain("| On disk | Skathi, One exe | 73.8 MiB |");
  });

  const release = pagePath("blog/skathi-0-13");
  test.skipIf(!existsSync(join(dist, release)))("every SIMD benchmark has matching bars and a Markdown table", () => {
    const reports: Record<string, Record<string, number[]>>[] = [
      ...Object.values(timings.app.nsPerCall),
      ...Object.values(timings.rust.nsPerCall),
    ];
    const expected = reports.map((report) => {
      const series = Object.values(report);
      const all = series.flatMap((methods) => Object.values(methods));
      const methods = [...new Set(series.flatMap((bars) => Object.keys(bars)))];
      return timings.elements.flatMap((_, i) => {
        const micros = all.every((values) => values[i]! >= 1000);
        return methods.flatMap((method) =>
          series.flatMap((bars) => {
            const ns = bars[method]?.[i];
            if (ns === undefined) return [];
            return [micros ? `${(ns / 1000).toFixed(3)} µs` : `${ns.toFixed(1)} ns`];
          }),
        );
      });
    });
    const html = read(release);
    for (const download of html.matchAll(/href="data:text\/markdown;charset=utf-8,([^"]+)" download="([^"]+)\.md"/g)) {
      const start = html.indexOf(`aria-labelledby="${download[2]}"`);
      expect(start, download[2]).toBeGreaterThanOrEqual(0);
      const figure = html.slice(start, download.index);
      const markdown = decodeURIComponent(download[1]!);
      const bars = [...figure.matchAll(/class="batch-value"[^>]*>([\d.]+ (?:ns|µs))</g)].map((m) => m[1]);
      const rows = [...markdown.matchAll(/\| ([\d.]+ (?:ns|µs))(?= \|)/g)].map((m) => m[1]);
      expect(rows, download[2]).toEqual(bars);
      const index = expected.findIndex(
        (values) => values.length === bars.length && values.every((v, i) => v === bars[i]),
      );
      expect(index, download[2]).toBeGreaterThanOrEqual(0);
      expected.splice(index, 1);
    }
    expect(expected).toHaveLength(0);
  });

  test("keeps the module overview and finds SDK types on the pages that use them", () => {
    const search = JSON.parse(read("search-index.json")) as SearchData;
    expect(read("std/index.html")).toContain('href="#skathigamepad"');
    expect(read("std.md")).toContain("[`skathi:gamepad`](#skathigamepad)");
    expect(read("std.md")).not.toContain("<StdModules");
    expect(read("std.md").match(/^# Skathi modules$/gm)).toHaveLength(1);
    for (const id of ["std", "web-platform"]) {
      expect(read(`${id}/declarations/index.html`)).toContain(`url=/${id}/`);
      expect(read(`${id}/index.html`)).not.toContain(`/${id}/declarations/`);
    }
    expect(search.records.some((r) => r[3].includes("/declarations/"))).toBe(false);
    for (const [page, symbol] of [
      ["web-platform/gamepad", "GamepadButton"],
      ["std/gamepads", "DeadZoneTarget"],
    ] as const) {
      const anchor = `type-${symbol}`;
      expect(read(pagePath(page))).toContain(`id="${anchor}"`);
      expect(read(`${page}.md`)).toContain(`### ${symbol}`);
      expect(read(`${page}.md`)).toContain("## Examples");
      expect(read("llms-full.txt")).toContain(read(`${page}.md`).trim());
      expect(search.records.some((r) => r[1] === symbol && r[3] === `/${page}/#${anchor}`)).toBe(true);
    }
    expect(read("std/time-span.md")).toContain("crates/sk-app/src/stdlib/time.rs");
    expect(read("shaders/floor-mod.md")).toContain("floorMod<let N : int>");
    expect(read("shaders/builtin-frost.md")).toContain("12px");
    expect(read("css/border-top-width.md")).toContain("| `2px` | Supported |");
  });

  test("has no broken internal page, asset, or heading links", async () => {
    for await (const file of new Bun.Glob("**/*.html").scan({ cwd: dist })) {
      const html = read(file);
      const base = new URL(file.replace(/index\.html$/, ""), "https://docs.test/");
      for (const match of html.matchAll(/(?:href|src)="([^"\s]+)"/g)) {
        const value = match[1];
        if (!value || /^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(value)) continue;
        const target = new URL(value, base);
        const path = decodeURIComponent(target.pathname).replace(/^\//, "");
        const resolved = join(dist, path.endsWith("/") || !path ? `${path}index.html` : path);
        expect(existsSync(resolved), `${file}: ${value}`).toBe(true);
        if (target.hash && resolved.endsWith(".html")) {
          const id = decodeURIComponent(target.hash.slice(1));
          expect(readFileSync(resolved, "utf8"), `${file}: ${value}`).toContain(`id="${id}"`);
        }
      }
    }
  });

  test("points every search result at a built page and heading", () => {
    const index = JSON.parse(read("search-index.json")) as SearchData;
    const pages = new Map<string, string>();
    for (const [, , , url] of index.records) {
      const [path = "", hash] = url.split("#");
      const file = `${path.replace(/^\//, "")}index.html`;
      if (!pages.has(file)) pages.set(file, existsSync(join(dist, file)) ? read(file) : "");
      expect(pages.get(file), url).not.toBe("");
      if (hash) expect(pages.get(file), url).toContain(`id="${hash}"`);
    }
  });
});
