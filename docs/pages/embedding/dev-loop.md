---
title: Dev loop and devtools
description: Hot reload inside your own executable. A dev build without the prod feature, sk dev --exe, the inspector on F12, and logs.
section: Embedding
order: 8
---

Rebuilding a payload and restarting your exe for every CSS tweak gets old fast. You do not have to: `sk dev` can run **your** exe instead of its own host, and the app hot-reloads inside it while your native modules, namespaces and surfaces stay right where they are.

## How it works

`sk dev` does two things: it builds the app into a dev output folder and watches the sources, and it starts a host with `SK_DIST` pointing at that folder. A Skathi build **without** the `prod` feature is exactly such a host: it boots whatever `SK_DIST` names, with the hot-reload loader, and takes no payload. Your exe built that way is one too.

## Set it up once

Give your crate a feature that turns `prod` on, on by default:

```toml title="Cargo.toml"
[dependencies]
skathi = { version = "0.15", default-features = false, features = ["types", "audio", "storages", "clipboard", "indexeddb", "webgpu", "lottie", "video", "hotkeys", "webview"] }

[features]
default = ["release"]
release = ["skathi/prod"]
```

Name the payload only when the feature is on. A dev build given a payload refuses it with `Error::PayloadNeedsProd`:

```rust
let mut builder = skathi::Builder::new()
    .module("notes", Notes::default())
    .setup(install_native_api);
#[cfg(feature = "release")]
{
    builder = builder.payload_file("app/dist/release/.sk/app.skpk");
}
```

## Run it

```sh
cargo build --no-default-features          # a dev build of your exe
cd app && bunx sk dev --exe ../target/debug/notes.exe
```

`sk dev` first asks your exe for its [native modules' types](/embedding/native-modules/types-and-testing/) (`notes.exe --sk-host-types`, which prints them and exits before any window) and writes `app/src/native-modules.d.ts` when they changed. Then it builds the app, starts your exe with the dev output, and watches:

- Edits to `.vue`, `.svelte`, `.ts` and `.css` apply in place, without a restart; component state survives where the framework allows.
- An edit to a `shaders/*.slang` effect recompiles it and reloads it in the running app.
- Your Rust side does not restart. Native modules, the `setup` hook's namespaces and surfaces stay registered across reloads; a reload drops the app's `on` handlers and the task promises still waiting.

A full reload of the page (from devtools, or `location.reload()`) runs your `on_reload` hooks: drop any JS callbacks the old page handed you there, as in [Native APIs](/embedding/native-api/#from-worker-threads-into-the-page).

When you change Rust, stop `sk dev`, rebuild, and start it again: a changed module signature reaches the app's types on that start. `sk types --exe <exe>` refreshes them without running the app, for example in CI before `vue-tsc`.

An exe built against a skathi older than 0.4 has no `--sk-host-types`; `sk dev` sees that and leaves the file alone.

## Devtools

F12 and `appDevtools.open()` start the [native inspector](/devtools/overview/) in a second process. One inspector serves all the app's windows. Use your own executable for that process. The .NET host forwards `--devtools` for you. In Rust, give the builder your executable's path and handle the flag before setting up the app.

```rust
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--devtools") {
        return skathi::run_exe();
    }
    let builder = skathi::Builder::new().inspector_exe(std::env::current_exe().unwrap());
    // …
}
```

With a leading `--devtools`, `skathi::run_exe()` starts the inspector directly. Without `inspector_exe`, F12 says why nothing opened. The [devtools command line](/devtools/scripting/) (`sk ctl`) still connects. The `no-devtools` feature compiles both out.

## The debugger

The [debugger](/devtools/debugger/) stops the app's JavaScript in the middle of a call. In a program of your own that can stop more than the app, so it works only when the program allows it. It runs on Windows and macOS.

What stands still in a pause of the window, the context `main`:

- **On Windows** Skathi's own thread. Your program runs on, but whatever waits for an answer of the app waits for the end of the pause.
- **On macOS** the main thread of your process, with all that you run there. Your other threads run on.

A worker or an isolate that pauses stops only its own thread.

### In Rust

Turn on the `debugger` feature for your dev build and allow it with `Builder::allow_debugger`:

```toml title="Cargo.toml"
[features]
debugger = ["skathi/debugger"]
```

```rust
static BUSY: AtomicBool = AtomicBool::new(false);

let builder = skathi::Builder::new().allow_debugger(
    // Asked before every pause. `false` lets the app run on.
    |context| !(context == "main" && BUSY.load(Ordering::SeqCst)),
    // The pause is over.
    |context| eprintln!("{context} runs again"),
);
```

Here the program refuses a pause of the window while it waits for the app itself and sets `BUSY`.

### In C

Add the setting `SKATHI_DEBUGGER`. The debugger is in the dev engine only, `dev/libskathi_0`; there `skathi_has_feature` answers 1 for `debugger`. The production engine takes the setting and never pauses.

```c
static int32_t SKATHI_CALL may_pause(void *user, skathi_slice context) {
    return atomic_load((atomic_int *)user); /* 0 allows it */
}

static atomic_int busy;
skathi_debugger debugger = {.pause = may_pause, .user = &busy};
skathi_setting setting = {.kind = SKATHI_DEBUGGER, .extra = &debugger, .count = 1};
options.settings = &setting;
options.setting_count = 1;
```

`resume` is optional. Keep the callbacks and `user` alive until the app has closed cleanly, or for as long as the process lives if it did not.

### What the callbacks may do

Both get the name of what pauses: `main`, `worker:<id>` or `isolate:<id>`. They run on the thread that pauses, inside the app's JavaScript. A step is the end of one pause and the start of another, so both are called for each.

| In the callbacks, and on any thread during a pause                      |                                                                                |
| ----------------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| `Handle::close`, `skathi_close`                                         | Safe. Ends the pause and closes the app                                        |
| `Handle::show`, `emit_to`, `emit_into`, `skathi_show`, `skathi_emit_to` | Safe. The app hears of it after the pause                                      |
| `Dispatcher::post`, `skathi_dispatch`, the reply to a call or a task    | Safe. It waits for the end of the pause, in a bounded queue where there is one |
| `Handle::is_closed`                                                     | Safe                                                                           |

Do not do these in the callbacks:

- Wait for the app (`wait`, `wait_ready`), or for a thread that waits for it. The app cannot answer, so your program hangs.
- Call the app's JavaScript, or anything of `HostContext`.
- Show a dialog that asks for permission. Decide from what your program already knows.

On other threads `wait` is fine, and `wait_ready` returns once the app has booted, which a pause during the start delays. Use a call with a timeout where that matters.

Closing the app ends every pause: `resume` is called for each one that began, then `wait` returns, and nothing is called after that. If the app does not close in time and `Exit::clean` is `false`, the last `resume` may be missing.

### When a pause is refused

The app runs on as if there were no breakpoint. `sk ctl debug` and [Sources](/devtools/sources/) say that your program refused, and where. If your program does not allow the debugger at all, they say that instead.

From .NET the debugger cannot be allowed. Run the app with `sk dev` without `--exe` to debug it; that host does not have your native modules.

## Logs and the allocator

The app's `console.*` output goes to the process's stdout and stderr, like the rest of your program's. Start from a terminal to see it, or capture it with your own logging.

The devtools `mem` command counts the Rust heap only when the host's allocator does the counting. Make it your global allocator to get those numbers in your exe:

```rust
#[global_allocator]
static GLOBAL: skathi::HostAllocator = skathi::HostAllocator;
```

It is optional; without it everything works and `mem` reports what it can see.

## In CI

The [testing guide](/guides/testing/)'s end-to-end specs drive a real host. To run them against your exe, build it with `prod`, build the payload with `sk publish --payload-only`, and start your exe from the spec as you start any program. `SK_WINDOW_FOCUS=never` keeps its window from taking the foreground on a developer's machine.

Next: [Shipping](/embedding/shipping/).
