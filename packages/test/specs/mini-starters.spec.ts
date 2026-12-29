import { expect, test } from "bun:test";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { create } from "../../cli/cli/create";
import { launch } from "../src/index";
import { until } from "./_edited-app";
import { build, miniHost, miniWorkDir, removeMiniWorkDir } from "./_mini-app";

test.skipIf(!miniHost)(
  "the Vue and Svelte starters fetch their packaged greeting, count clicks and reset",
  async () => {
    const work = miniWorkDir();
    try {
      for (const [template, name, title] of [
        ["minimal", "vue-starter", "Vue Starter"],
        ["svelte", "svelte-starter", "Svelte Starter"],
      ] as const) {
        const source = join(work, "source", template);
        create(source, { name, template, platforms: ["windows"], agents: "none" });
        // The test workspace uses Skathi's Svelte compiler without the template's optional Vite plugin.
        if (template === "svelte") writeFileSync(join(source, "vite.config.ts"), "export default {};\n");
        const { out: exe } = await build(work, name, source, "debug");
        const app = await launch({ app: name, exe, packaged: name });
        try {
          expect(await app.locator(".title").textContent()).toBe(title);
          const ext = template === "minimal" ? "vue" : "svelte";
          expect(await app.locator(".lead").textContent()).toBe(
            `${title.split(" ")[0]} on a native GPU renderer. Edit src/App.${ext} and save.`,
          );
          await until("packaged greeting", async () => (await app.query(".hint")).nodes.length > 0);
          for (const [i, count] of ["0 clicks", "1 click", "2 clicks", "0 clicks"].entries()) {
            if (i)
              await app
                .locator(i === 3 ? ".ghost" : ".button")
                .first()
                .click();
            expect(await app.locator(".count").textContent()).toBe(count);
            expect(await app.locator(".hint").textContent()).toBe(
              `Hello from assets/hello.txt, packaged with ${title}.`,
            );
          }
        } finally {
          await app.close();
        }
      }
    } finally {
      await removeMiniWorkDir(work);
    }
  },
  150_000,
);
