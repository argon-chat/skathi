import type { APIRoute } from "astro";
import { getDocs, markdownUrl, sections, statusLabels } from "../lib/docs";

export const GET: APIRoute = async ({ site }) => {
  if (!site) throw new Error("Set site in the Astro configuration to generate documentation URLs.");
  const pages = await getDocs();
  const groups = sections.map(
    (section) =>
      `## ${section}\n\n${pages
        .filter((page) => page.data.section === section)
        .map(
          (page) =>
            `- [${page.data.title}](${new URL(markdownUrl(page.id), site)})${page.data.status ? ` (${statusLabels[page.data.status]})` : ""}: ${page.data.description}`,
        )
        .join("\n")}`,
  );
  return new Response(
    [
      "# Skathi",
      "> Build native desktop applications with Vue, TypeScript, a GPU renderer, and JavaScriptCore.",
      "Start an app with `bun create skathi my-app`. The packages are @skathi-native/runtime and @skathi-native/cli (the sk command).",
      [
        "A Skathi app is not a web page: there is no browser engine, no Node and no second process. Before writing code for one, read the page for each feature you use; do not assume browser or Electron behavior.",
        "- No HTML parser: `innerHTML`, `v-html` and `{@html}` insert nothing.",
        "- No `float`, no right-to-left layout, no boxes inside a line of text; `filter` takes only some functions. `sk check` reports the CSS the renderer does not apply.",
        "- No `alert()`, `confirm()`, built-in context menu, `window.open()` windows, WebGL, WebRTC, service workers or custom elements.",
        "- No Node modules: files, processes, the network and the OS are `skathi:*` modules; the window, tray and shell are `app*` objects of `skathi:app`.",
        "- Visual effects CSS has no property for are Slang shaders applied with `--shading`.",
        "- After a change, run `sk check` and fix what it reports; `sk ctl` reads and drives the running app from a shell.",
      ].join("\n"),
      `Full documentation: ${new URL("/llms-full.txt", site)}`,
      ...groups,
    ].join("\n\n"),
    { headers: { "Content-Type": "text/plain; charset=utf-8" } },
  );
};
