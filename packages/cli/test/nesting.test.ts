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
  expect(svelte.css).toMatch(/\.svelte-/);
  for (const css of [vue.code, svelte.css]) {
    expect(css).toContain("button");
    expect(css).toContain(":hover");
    expect(fileFindings("Panel.css", css, false)).toEqual([]);
  }
});
