---
title: Turning devtools off and release builds
label: Release builds
description: Turn the devtools listener off in a build that has it, at startup or at runtime, and what a published build without devtools leaves out.
section: Devtools
order: 11
---

The app’s local listener serves both the native inspector and [scripts](/devtools/scripting/). Opening the inspector starts another process of the app’s executable with `--devtools`. Closing the inspector leaves the app listening for the next connection.

## Turn devtools off

In a build that includes devtools, you can control the listener at startup and while the app runs.

- `"devtools": false` in `sk.config.json`, at the top level or in the `window` block, starts the app with devtools off. F12 won’t open the inspector and the app opens no devtools port. See [`window.devtools`](/window-api/config-window-devtools/).
- `appDevtools.disable()` and `appDevtools.enable()` switch them at runtime. `appDevtools.onChange()` reports the change, and `appDevtools.isEnabled()` reads it.
- The environment variable `SK_DEVTOOLS=1` turns them on and refuses `disable()`, which is useful to inspect an app that turns them off. `SK_DEVTOOLS=0` starts with them off.

Disabling devtools closes the listener and removes its handshake file. An attached inspector shows **DevTools are turned off**. To disable only the F12 shortcut, set `SK_DEVTOOLS_KEY=off`. The local port and `appDevtools.open()` still work.

F12 in an app with devtools off prints why nothing opened, once, to the terminal and the console.

## Release builds

`sk publish` records `publishDevtools` in the payload and selects a host to match. Set `"publishDevtools": true` in `sk.config.json` to keep the inspector for a private release build. The production bundle still omits [component debug information](/devtools/components/#if-the-tree-is-empty).

`sk publish` without `"publishDevtools": true` marks the payload as published without devtools and stamps it into a host built without them. The inspector, F12 and the local port are not in the executable. `SK_DEVTOOLS=1` and `appDevtools.enable()` have no effect.

`appDevtools` still exists in that build, so code that calls it does not need a check. `appDevtools.available` is `false`, `isEnabled()` returns `false`, and `open()` returns `false` and prints an advisory.

On Windows x64 and macOS arm64, `sk publish --aot` with `"publishJit": false` and `"publishDevtools": true` uses the `aot-nojit-devtools` workload. The native inspector runs from the app's executable. Console expressions run in the app's interpreter, and the [debugger](/devtools/debugger/#where-it-does-not-work) does not work there. See [Ship without the JIT](/guides/aot/#ship-without-the-jit).

### Embedded hosts

An app [embedded in your own executable](/embedding/dev-loop/#devtools) runs on whatever host you build. Its devtools are compiled in unless you turn on the `no-devtools` feature of the `skathi` crate. Such a host still honours a payload published without devtools: they start off, as with `"devtools": false`, and no port is opened. On a host with a JIT, `SK_DEVTOOLS=1` or a call to `appDevtools.enable()` can turn them on. A no-JIT host requires the payload to allow devtools. Build the release exe with `no-devtools` to leave them out entirely.

## Why to keep it off for users

The inspector's connection can evaluate JavaScript in your app. It listens on `127.0.0.1` only and requires a token the app writes into a handshake file, but a published build with devtools still lets a program on the same machine that can read that file drive the app. Keep `publishDevtools` off for apps you ship to users.

To inspect a release-like build yourself, use `sk build` (a debug build of the same app, with devtools) or a separate `sk publish` with `publishDevtools` turned on that you do not distribute.
