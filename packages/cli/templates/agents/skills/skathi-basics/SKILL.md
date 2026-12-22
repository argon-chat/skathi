---
name: skathi-basics
description: Write or change code in a Skathi app — Vue or Svelte components, CSS, and TypeScript that touches the DOM, the window or the system. Skathi is not a browser and not Node; use this before writing from web or Electron habits, to find what replaces a missing API, and to check the result with sk check.
---

# Write code for Skathi

A Skathi app is Vue or Svelte running in JavaScriptCore, drawn by Skathi's own renderer. Code that
assumes a browser usually builds and then silently does nothing, so the work is: look the feature
up, write it, let `sk check` judge it.

## 1. Look it up first

Before using a DOM API, a CSS property, an element or a system feature this project does not already
use, find it:

| What                                       | Where                                                             |
| ------------------------------------------ | ----------------------------------------------------------------- |
| Globals, elements, `import.meta.env`       | `node_modules/@skathi-native/runtime/env.d.ts`                    |
| The module `skathi:<name>`                 | `node_modules/@skathi-native/runtime/src/std/<name>.ts`           |
| A CSS property's status and differences    | https://skathi.land/css.md                                        |
| A web API's status                         | https://skathi.land/web-platform.md                               |
| Elements with native behaviour             | https://skathi.land/elements/overview.md                          |
| Every other page                           | https://skathi.land/llms.txt lists them, each as a `.md` URL      |
| What a Vue or Svelte feature does here     | https://skathi.land/guides/vue-support.md, `…/svelte-support.md`  |

Grep these files for a name before writing it. `env.d.ts` declares only what the host provides, so a
global that is not there does not exist.

## 2. Replace what a browser, Electron or Node would give

| Habit                                             | In Skathi                                                                              |
| ------------------------------------------------- | -------------------------------------------------------------------------------------- |
| `innerHTML`, `v-html`, `{@html}`                  | Components. For Markdown, parse to tokens and render each with a component or `h()`     |
| `float`, inline boxes inside text                 | Flexbox and grid                                                                       |
| `alert()`, `confirm()`, `prompt()`, `<dialog>`    | A dialog component of your own                                                         |
| The browser's context menu                        | `SkContextMenu`, or your own menu from a `contextmenu` handler                         |
| `window.open()`, a second `BrowserWindow`         | `SkWindow` around part of the component tree                                           |
| `-webkit-app-region`, `data-tauri-drag-region`    | `app-region: drag`                                                                     |
| `createWebHistory()`, `createWebHashHistory()`    | `createMemoryHistory()`                                                                |
| `<a href="/page">`                                | The router's link. `<a href>` opens only `http`, `https` and `mailto`, in the system   |
| Form validation attributes, a navigating submit   | Cancel the submission and validate in the handler                                      |
| `v-model.lazy`                                    | A draft value copied on `blur` or Enter                                                |
| `<style module>`                                  | `<style scoped>` with plain class names                                                |
| `fs`, `path`, `child_process`, `net`, `os`        | `skathi:fs`, `skathi:process`, `skathi:network`, `skathi:os`                           |
| The main process, preload, IPC                    | Nothing: call the function. Native code is a `native:<name>` module                    |
| `Tray`, `globalShortcut`, `shell`                 | `appTray`, `appHotkeys`, `appShell` from `skathi:app`                                  |
| `BrowserWindow` methods, `window.resizeTo()`      | `appWindow` from `skathi:app`; its reads are reactive, never poll them                 |
| File dialogs                                      | `showOpenFilePicker()` and its siblings, or `<input type="file">`                      |
| `electron-store`, `safeStorage`                   | `localStorage`, IndexedDB, `appStorage`                                                |
| WebGL                                             | WebGPU on `<canvas>`, shaders in Slang                                                 |
| `filter: contrast()`, `sepia()`, `hue-rotate()`   | A `--shading` effect, or an SVG `feColorMatrix` through `filter: url(#id)`             |
| A CSS effect that does not exist (glass, grain)   | A `--shading` effect in `shaders/`                                                     |
| `SharedWorker`, `SharedArrayBuffer` across threads | A Web Worker with messages; each worker has its own VM                                |

There is no replacement for WebRTC, service workers, custom elements, Vapor mode or `Notification`.
Say so rather than writing code that calls them.

## 3. Keep it cheap

- Render what can be seen: virtualize a list of thousands of rows.
- Draw a selection or hover as one overlay, not as a class every row computes.
- Change one class or CSS variable on a shared parent instead of a style on every item.
- Animate with CSS transitions, `@keyframes` or `element.animate()`. Not with style writes from
  `requestAnimationFrame`, and not by calling `element.animate()` per frame.
- Prefer `transform` and `opacity`; other properties may snap instead of interpolating.
- Measure in a `ResizeObserver` or `requestAnimationFrame` callback. In `keydown`, `mousedown`,
  `wheel`, `focus` and `blur` handlers a geometry read answers from the last painted frame.
- Do not call `getComputedStyle()` in a loop.

https://skathi.land/guides/best-practices.md has each of these with the code.

## 4. Check

Run the project's `check` and `typecheck` scripts. `sk check` reads the app the way a build does and
reports, with file and line, the CSS the renderer does not apply (`SK4xxx`), the framework features
that do not work (`SK5xxx`) and the permissions the code needs (`SK6xxx`).

- Fix every finding in the app's own files. `sk explain SK5003` prints what a code means and the fix.
- Do not hide a finding with `check.allow` in `sk.config.json` to make the report pass. That is for
  a finding the project's owner has accepted.
- A finding grouped under a dependency (`SK4005`, `SK5013`) means the package leans on something
  Skathi lacks; say so and propose another package when the feature matters.

A change that is visible or interactive is not done until it has been seen to work in the running
app: the `skathi-verify` skill.
