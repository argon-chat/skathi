---
name: skathi-windows
description: Work on the windows of a Skathi app — the main window's size, state, theme and backdrop, a custom title bar with drag regions and caption buttons, a second window (palette, inspector, settings, overlay, tooltip), a context menu or dropdown, asking before close, hiding to the tray and coming back. Use for anything that would be BrowserWindow, a Tauri window, window.open() or -webkit-app-region elsewhere.
---

# Windows of a Skathi app

One process, one JavaScript realm, one component tree. The main window paints the tree; every other
window paints a part of the same tree. There is no window object to create, no IPC and no second
page.

## 1. Find where the setting belongs

| Setting                                                             | Where                                                    |
| ------------------------------------------------------------------- | -------------------------------------------------------- |
| Initial size, start position, monitor                               | `window` in `sk.config.json`. Read once; needs a restart |
| `resizable`, `minimizable`, `maximizable`, `titleBarStyle`          | `window` in `sk.config.json` only                        |
| Title, backdrop, theme, always on top, title bar height             | `sk.config.json`, `defineWindow()` in `main.ts`, or `appWindow` at run time |
| Size, position, minimum size, maximize, fullscreen, progress, badge | `appWindow` at run time                                  |

`frame: false` and `titleBarStyle: "hiddenInset"` do nothing. A creation-time key passed to
`defineWindow()` prints an advisory and does nothing.

## 2. The main window: `appWindow`

```ts
import { appWindow } from "skathi:app";

appWindow.title = "Notes";
appWindow.toggleMaximize();
appWindow.setBounds({ width: 420 });
```

- Every verb is synchronous and returns `undefined`. Do not `await` it.
- Every getter and every `is*()` and `get*()` method is reactive in a Vue template, `computed` and
  `watch`, and in Svelte markup, `$derived` and `$effect`. Read `appWindow.isMaximized()` in the
  template; do not poll it and do not mirror it into state from an event.
- `innerWidth`, `devicePixelRatio` and the other web globals are plain numbers and not reactive.
- State events (`maximize`, `unmaximize`, `minimize`, `restore`, `move`, `fullscreenchange`,
  `close-requested`) fire on `appWindow`, not on `window`. `resize`, `focus` and `blur` fire on both.
  They carry no payload: read the state from `appWindow` in the handler.
- `getBounds()` right after `setBounds()` can still return the old rect. Read it in the `move` or
  `resize` handler.
- Nothing is remembered between launches. Save the normal bounds and a `maximized` flag yourself
  (not the bounds of a minimized or fullscreen window) and apply them in `main.ts` before mounting.
- Theme: `appWindow.theme` is `"system"`, `"light"` or `"dark"` and drives
  `@media (prefers-color-scheme)`. Backdrop: `appWindow.backdrop` (`"mica"`, `"acrylic"`,
  `"transparent"`, `"none"`); it shows only where the app paints no opaque background.

## 3. A custom title bar

With `"titleBarStyle": "hidden"`, the default, the app draws the bar.

```css
.titlebar {
  height: env(titlebar-area-height, 36px);
  padding-left: env(titlebar-area-x, 0px);
  app-region: drag;
}
.titlebar button,
.titlebar input {
  app-region: no-drag;
}
@media (display-mode: fullscreen), (display-mode: standalone) {
  .titlebar {
    display: none;
  }
}
```

- `app-region` is inherited. Give every button, field, tab and menu in the bar `app-region: no-drag`:
  on macOS and Linux a press on a control left inside the drag region moves the window instead.
- Always write the fallback of `env(titlebar-area-*)`: the values are undefined in fullscreen.
- On macOS the traffic lights stay at the left; `env(titlebar-area-x)` is past them.
- Do not add a `dblclick` handler that maximizes. The OS does it for a drag region.
- Caption buttons are the host's (`titleBarOverlay`) or your own elements marked with
  `--window-control`; read https://skathi.land/guides/custom-title-bar.md before drawing them.

## 4. Another window: `SkWindow`

Mount it to open the window, unmount it to close it.

```vue
<SkWindow v-if="settingsOpen" title="Settings" :bounds="{ width: 520, height: 640 }" @close="settingsOpen = false">
  <SettingsPanel />
</SkWindow>
```

In Svelte the same with `{#if}`, camelCase props and callback props such as `onclose`.

- **Always handle `@close`** by unmounting. Without it, the closed window's content reappears inline
  in the main window.
- The content is not remounted and shares every store and ref with the main window. Do not write
  code that synchronizes state between windows.
- Inside a pop-out, `window.innerWidth`, `matchMedia()`, `appWindow` and `document.title` still
  describe the **main** window. CSS `@media`, `env()` and `position: fixed` are evaluated against the
  pop-out. For the pop-out's size use `@resize` or the exposed `width` and `height`.
- `chrome`, `cover`, `taskbar`, `focusable` and `resizable` are read once. To change one, remount
  with a `:key` (`{#key}` in Svelte) that includes the value.
- A palette or inspector: `:taskbar="false"`, `activate` left off. A click-through overlay:
  `cover="monitor"`, `ignoreMouseEvents`, `:focusable="false"`, `backdrop="transparent"`,
  `chrome="hidden"`. Keep an overlay mounted and toggle `visible` rather than remounting it.
- A pop-out cannot refuse to close, and all of them close with the main window.
- `window.open()` never opens a window.

Several props work on Windows only, and Wayland ignores positions and `alwaysOnTop`. Check the
platform table in https://skathi.land/guides/pop-out-windows.md and put such props behind
`os.platform` from `skathi:os`.

## 5. Menus

`SkContextMenu` with `SkMenuItem`, `SkMenuSeparator` and `SkSubmenu` opens in native popups that can
extend past the window's edge. Call `open(event, context)` from a `contextmenu` handler, or
`open(element, context)` for a dropdown. There is no built-in context menu, not even in a text field.

## 6. Closing and the background

A close the user starts runs `close-requested` on `appWindow`, then `beforeunload`, then `pagehide`.

```ts
appWindow.addEventListener("close-requested", (e) => {
  if (hasUnsavedWork()) e.preventDefault();
});
```

- The decision is synchronous. Call `preventDefault()` first, show your own dialog, then call
  `appWindow.close()`, which skips `close-requested` and does not loop.
- An exception thrown in the listener counts as permission to close.
- `beforeunload` shows no dialog. Use `close-requested`.
- Save state in `pagehide`: it fires on every way the app closes or quits.
- To keep running in the background: cancel the close and call `appWindow.hide()`. Then give a way
  back, or the user has none: `"singleInstance": true` in `sk.config.json` with the `launch` event of
  `appLaunch`, and a tray icon with `appTray`. Call `appWindow.show()` from both.
- Closing the main window quits the app on every OS, macOS included.

## 7. Check it

Run the project's `check` script, then look at the windows in the running app with the
`skathi-verify` skill: `bunx sk ctl windows` lists them with their ids, and `--window <id>` aims any
command at a pop-out. Say which platforms the change was seen on; window behaviour differs per OS.

## Reference

- https://skathi.land/guides/windows.md
- https://skathi.land/guides/custom-title-bar.md
- https://skathi.land/guides/pop-out-windows.md
- https://skathi.land/guides/closing-and-background.md
- https://skathi.land/window-api.md: every `appWindow` member, `SkWindow` prop and `window` key.
- https://skathi.land/app-api.md: `appTray`, `appHotkeys`, `appLaunch`, `appShell` and the rest.
