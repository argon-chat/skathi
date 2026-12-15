# {{productName}}: instructions for agents

A Skathi desktop app written in {{framework}}. The components run in JavaScriptCore and Skathi's own
renderer lays out and paints them. There is no browser engine, no Node and no second process, so code
written from web or Electron habits often compiles and then does nothing.

## Commands

Run the `package.json` scripts with the project's package manager.

| Script      | What it does                                                                          |
| ----------- | ------------------------------------------------------------------------------------- |
| `dev`       | `sk dev`: the app with hot reload                                                     |
| `check`     | `sk check`: the CSS, framework features and APIs that will not work, by file and line |
| `typecheck` | the type checker                                                                      |
| `build`     | `sk build`: a build with devtools                                                     |
| `publish`   | `sk publish`: the build to ship                                                       |

Run `check` and `typecheck` after every change and fix what they report in the app's own files.
`sk explain <code>` explains a finding such as `SK4001`, with an example and the fix.

## Look the API up, do not guess it

- The types are the source of truth: `node_modules/@skathi-native/runtime/env.d.ts` for globals and
  elements, `node_modules/@skathi-native/runtime/src/std/<name>.ts` for the module `skathi:<name>`.
- The documentation index is https://skathi.land/llms.txt. Every page it lists is Markdown at the
  linked `.md` URL; read the page for the feature before using it.
- An advisory in the app's console ("… is not supported", "this handler will never fire") is a bug in
  the code that caused it, not noise.

## What is not here

- **No HTML parser.** `innerHTML`, `v-html` and `{@html}` insert nothing. Render data with components.
- **No inline formatting context.** Text wraps inside its own box; boxes do not flow inside a line of
  text. No `float`, no right-to-left layout, no 3D transforms. `filter` and `backdrop-filter` take
  only some functions. Lay out with flexbox and grid.
- **No browser chrome.** `alert()`, `confirm()` and `prompt()` show nothing, there is no built-in
  context menu, `window.open()` opens no window and `new Notification()` shows nothing. `<dialog>`
  and `<details>` have no behaviour of their own.
- **No navigation.** One document, no address bar: use a memory history for a router, and cancel
  form submissions. Constraint validation does not run.
- **No WebGL, WebRTC, service workers, `SharedWorker` or custom elements.** WebGPU, Canvas 2D and Web
  Workers exist.
- **No Node modules.** `fs`, `path`, `child_process` and `net` are `skathi:fs`, `skathi:process`,
  `skathi:network` and the other `skathi:*` modules, imported by name with nothing to install.

## What is here instead

- The window, tray, global hotkeys, shell and permissions: `appWindow`, `appTray`, `appHotkeys`,
  `appShell` and the other `app*` objects of `skathi:app`.
- More windows: the `SkWindow` component around a part of the same component tree.
- Context menus and dropdowns: the `SkContextMenu` component.
- A draggable title bar: `app-region: drag` in CSS.
- A visual effect CSS has no property for (glass, grain, glow, ripples): a shader applied with the
  `--shading` property, written in Slang under `shaders/`.
- Custom drawing: `<canvas>` with a 2D or WebGPU context.

## Cost

Every element is a native node that exists whether or not it is in view, and every style or text
change is a call into the native tree. Virtualize long lists, animate with CSS transitions,
`@keyframes` or `element.animate()` rather than a `requestAnimationFrame` loop of style writes, and
measure layout in a `ResizeObserver` or `requestAnimationFrame` callback rather than in a key or mouse
handler, where geometry reads answer from the last painted frame.
