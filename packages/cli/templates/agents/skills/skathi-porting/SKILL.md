---
name: skathi-porting
description: Move an existing Electron, Tauri or browser app, or a part of one, to Skathi — decide whether it fits, map the main process, preload, IPC, BrowserWindow, tray, dialogs and Node modules to their Skathi counterparts, and do the work in an order that keeps the app running. Use when asked to port, migrate or bring over code that was written for a browser engine.
---

# Port an app to Skathi

An Electron or Tauri app is a web page in a browser engine with a second process beside it. A Skathi
app is one process with no browser engine. So a port does two things: the second process goes away
and most of what crossed to it becomes a function call, and the page keeps only what Skathi
implements of the web platform.

## 1. Decide whether it fits, before any work

Stop and report to the owner if one of these is true:

- **The UI is not Vue 3 or Svelte 5.** React, Angular or Solid is a rewrite of the UI, not a port.
- **The app needs a browser.** A rich-text editor on `contenteditable`, or pages that render HTML
  they download, can only live in an `<iframe>`, which is the system webview.
- **A library it cannot lose needs WebRTC, service workers, `SharedWorker` or WebGL.**

Then let the checker read the app as it is:

```sh
bun add -d @skathi-native/cli @skathi-native/runtime
bunx sk check
```

It reads the app and every package the bundle includes and reports the CSS the renderer does not
apply, the framework features it lacks and code that will not run. `bunx sk check --format json`
gives the same as one object. A long report from one package is a reason to look for another
package. Summarize the findings for the owner before changing code: what works, what needs a
replacement, what has none.

## 2. What replaces what

| From                                                 | In Skathi                                                                    |
| ---------------------------------------------------- | ---------------------------------------------------------------------------- |
| The main process, the preload script, `contextBridge` | Nothing. The app's script is the app                                        |
| `ipcRenderer.invoke` / `ipcMain.handle`, `#[tauri::command]` | A function of a native module, called in process: the `skathi-native-module` skill |
| `webContents.send`, `emit` / `listen`                | An event of a native module, or plain JavaScript when both ends were JavaScript |
| The main `BrowserWindow`, `tauri.conf.json` windows  | `window` in `sk.config.json`, `appWindow` at run time                        |
| More windows                                         | `SkWindow`: the `skathi-windows` skill                                       |
| `frame: false`, `data-tauri-drag-region`             | `titleBarStyle` and `app-region: drag`                                       |
| `app.quit()`, `app.relaunch()`                       | `app.quit()`, `app.restart()` from `skathi:app`                              |
| Single instance, deep links                          | `"singleInstance": true` and `appLaunch`                                     |
| `Tray`, `globalShortcut`, `shell`                    | `appTray`, `appHotkeys`, `appShell`                                          |
| Open and save dialogs                                | `showOpenFilePicker()` and its siblings, or `<input type="file">`            |
| `dialog.showMessageBox`, a context `Menu`            | Your own dialog component; `SkContextMenu`                                   |
| `clipboard`                                          | `navigator.clipboard`                                                        |
| `electron-store`, `safeStorage`, the store plugin    | `localStorage`, IndexedDB, `appStorage` for encryption at rest               |
| `desktopCapturer`                                    | `appCapture` with `getDisplayMedia()`                                        |
| `<webview>`, `BrowserView`                           | `<iframe>`                                                                   |
| `fs`, `path`, `child_process`, `net`                 | `skathi:fs`, `skathi:process`, `skathi:network`; `skathi:ffi` for a C library |
| A Node-API addon                                     | A native module, or `skathi:ffi` when the addon wraps a C library            |
| `Notification`                                       | None. A native module of the app can show one                                |
| `autoUpdater`, the bundler's installer               | `sk package` writes the installers, NSIS included; updates are the app's own  |

Not every handler needs Rust. Code that lived in the main process only because the page could not
do something, and that a Skathi API now covers, moves into the app's script and the handler is
deleted. Reach for a native module only for what no `skathi:*` module or `app*` object does.

## 3. What the page loses

- `innerHTML`, `v-html`, `{@html}`: nothing is inserted. Render data with components.
- Boxes inside a line of text, `float`, right-to-left layout.
- `alert()`, `confirm()`, `prompt()`, the built-in context menu.
- `SharedArrayBuffer` between threads; a worker has its own VM and no DOM.
- A breakpoint debugger. The inspector has elements, styles, console, network, storage and a frame
  profiler.

The `skathi-basics` skill has the replacements.

## 4. Keep the web build while porting

`sk` reads the app's own `vite.config.ts`, so the same sources can build for the browser and for the
desktop. Branch where the two differ:

```ts
const native = import.meta.env.SK;
```

Give `sk.config.json` an `aliases` entry for a module that needs a different implementation on each
side. A `native:` import needs a stand-in in the web build.

## 5. The order

1. Run `sk check` on the app as it is and settle the libraries it names.
2. Get the window up: write `sk.config.json`, start `sk dev`, and stub what the preload script
   exposed so the app mounts.
3. Fix what looks wrong. The check's CSS findings and `sk ctl rules <selector>` say why an element is
   not styled as the browser styled it.
4. Replace the stubs one feature at a time: a Skathi API where there is one, a native module where
   there is not.
5. Move the other windows into `SkWindow`, and delete the code that synchronized state between them.
6. Package it: `sk package` writes the installers. Updates stay the app's own, and the old version stays
   installed until something uninstalls it.

After each step the app must still start. Check it with the `skathi-verify` skill, and report what
was ported, what was replaced by what, and what was left out and why. Do not port to AOT as part of
this: it is experimental and a ported app runs without it.

## Reference

- https://skathi.land/guides/porting.md
- https://skathi.land/sk-check.md
- https://skathi.land/web-platform.md and https://skathi.land/css.md: everything by name.
- https://skathi.land/architecture.md: what runs where.
