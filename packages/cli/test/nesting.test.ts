import { expect, test } from "bun:test";
import { join } from "node:path";
import { compileStyle } from "@vue/compiler-sfc";
import { compileSvelte } from "../svelte";
import { fileFindings } from "../check/css";

test("Vue and Svelte scope nested styles without losing the parent", async () => {
  const source = ".panel { & > button { opacity: .4 } &:hover { opacity: .7 } }";
  const vue = compileStyle({ source, filename: "Panel.vue", id: "data-v-panel", scoped: true });
  expect(vue.errors).toEqual([]);
  const svelte = await compileSvelte(
    join(import.meta.dir, "../../.."),
    "Panel.svelte",
    '<div class="panel"><button>Go</button></div><style>' + source + "</style>",
    { dev: false, filename: "Panel.svelte" },
  );
  expect(vue.code).toContain("[data-v-panel]");
  if (svelte.css === null) throw new Error("Missing compiled component styles");
  expect(svelte.css).toMatch(/\.svelte-/);
  for (const css of [vue.code, svelte.css]) {
    expect(css).toContain("button");
    expect(css).toContain(":hover");
    expect(fileFindings("Panel.css", css, false)).toEqual([]);
  }
});

test("nested diagnostics preserve selectors through groups and point at the child", () => {
  const valid = ".panel { @media (width >= 1px) { @layer base { > button { &:hover { color:red } } } } }";
  expect(fileFindings("Panel.css", valid, false)).toEqual([]);
  expect(fileFindings("Panel.css", valid.replace(":hover", ":lang(en)"), false)).toEqual([]);
  const invalid = valid.replace(":hover", ":modal");
  const issues = fileFindings("Panel.css", invalid, false);
  expect(issues.map((issue) => issue.code)).toEqual(["SK4003"]);
  expect(issues[0]?.range.start.character).toBe(invalid.indexOf("&"));
});
