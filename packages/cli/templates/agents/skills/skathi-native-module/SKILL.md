---
name: skathi-native-module
description: Give a Skathi app native code — a Rust function, worker task or event the app imports from "native:<name>", in a Rust program that embeds the app. Use when the app needs something no skathi:* module or app* object does (a native library, a system API, heavy computation in Rust), when editing an impl block marked skathi::module, when an import of a native module does not type-check or throws "not embedded", and when porting IPC handlers or Tauri commands.
---

# Native modules

A native module is an `impl` block of Rust methods on one side and an `import` on the other. It
lives in a Rust program that embeds the app with the `skathi` crate; the app's script calls it in
process, with no IPC, no channel names and no JSON by hand.

## 1. Is a native module the right tool

Go down this list and stop at the first that fits:

1. A `skathi:*` module or an `app*` object already does it: files, processes, the network, the OS,
   USB, HID, serial, images, the tray, hotkeys. Look in
   `node_modules/@skathi-native/runtime/src/std/`.
2. A C library does it: `skathi:ffi` loads it from the app's script, with no Rust program.
3. Long JavaScript work: a Web Worker.
4. Otherwise, a native module.

A native module needs a Rust program. Look for a `Cargo.toml` with a `skathi` dependency beside or
above the app. If there is none, the app runs on the prebuilt host and adding a Rust program changes
how the project builds, runs and ships: say so and get the owner's yes before starting, then follow
https://skathi.land/embedding/first-embedder.md for the program itself (the static CRT on Windows,
the build script, `main`). The crate and `@skathi-native/cli` must be the same version.

## 2. Write the module

```rust
#[skathi::data]
#[serde(rename_all = "camelCase")]
pub struct FolderSize {
    pub files: u32,
    pub total_bytes: u64,
}

pub struct Files {
    recent: std::sync::Mutex<Vec<String>>,
}

#[skathi::module(events(changed = String))]
impl Files {
    pub fn recent(&self) -> Vec<String> {
        self.recent.lock().unwrap().clone()
    }

    #[task]
    pub fn folder_size(&self, path: String) -> Result<FolderSize, String> {
        measure(&path)
    }
}
```

Register it on the builder: `skathi::Builder::new().module("files", files)`.

| In Rust                         | Runs on            | The app gets            |
| ------------------------------- | ------------------ | ----------------------- |
| a `pub fn` taking `&self`       | the UI thread      | a value, or a throw     |
| the same with `#[task]`         | a worker thread    | a promise               |
| `events(name = Type)`           | sent from any thread with `Handle::emit_to` | `on("name", handler)` |

Rules the compiler enforces, so write to them from the start:

- `&self` only. State that changes goes behind a `Mutex` or an atomic, and the type must be
  `Send + Sync + 'static`.
- Owned parameter types, at most eight, no generics, no `async fn`. `&str` and slices of numbers
  (`&[u8]`, `&[f32]`) are the borrowed exceptions, in functions only; a task takes the owned type.
- Every struct or enum that crosses gets `#[skathi::data]`.
- A method cannot be named like a JS keyword (`delete`) or `available`, `on`, `off`.

And the one the compiler cannot:

- **A plain `pub fn` holds up the UI while it runs.** A lookup in memory is fine. Anything that
  touches a disk, a network or a lock another thread holds, or takes more than a millisecond or two,
  is a `#[task]`.

Names: `folder_size` is `folderSize` in the app, and fields follow `#[serde(rename_all)]`. Event
names are used as written, so write `events(windowChanged = …)`.

## 3. Use it from the app

Generate the types from the built program, then import:

```sh
cargo build
bunx sk types --exe ../target/debug/<program>      # writes src/native-modules.d.ts
```

```ts
import { available, folderSize, on, recent } from "native:files";

const files = recent();
const { totalBytes } = await folderSize(path);
const stop = on("changed", (path) => refresh(path));
```

- Commit `src/native-modules.d.ts`. Do not edit it by hand, and regenerate it after every change to
  a Rust signature. `Cannot find module 'native:files'` means it was not generated.
- A program that registers elements (`Builder::element`) also gets `src/native-elements.json`, the list of its
  tags. Commit it too: without it `<my-tag>` is taken for a Vue component.
- An `Err` is a thrown `Error` (a rejected promise for a task) whose `message` is the text; a struct
  error arrives in `error.data`. A panic is an `Error` too, never a crash. A wrong argument is a
  `TypeError` that names the function and the argument.
- Under plain `sk dev`, with no program, the import still resolves: `available` is `false`, every
  function throws that the app is not embedded, and `on` never fires. Check `available` wherever the
  app must also run that way.
- A worker has no native modules. Call them from the app's thread.

## 4. Run and check

Build the program without its `prod` feature and let `sk dev` drive it, so the app hot-reloads
inside the real program:

```sh
bunx sk dev --exe ../target/debug/<program>
```

After a Rust change: stop `sk dev`, rebuild, start it again. Then check the call with the
`skathi-verify` skill, for example `bunx sk ctl eval "<expression>"` and `bunx sk ctl logs`. Run the
project's `typecheck` script as well: a renamed field shows there first.

## Reference

- https://skathi.land/embedding/native-modules.md: the tour.
- https://skathi.land/embedding/native-modules/values.md: every Rust type and what it is in the app.
- https://skathi.land/embedding/native-modules/errors-and-tasks.md
- https://skathi.land/embedding/native-modules/events.md
- https://skathi.land/embedding/native-modules/types-and-testing.md: the `.d.ts`, tests, CI.
- https://skathi.land/embedding/dev-loop.md: `sk dev --exe`.
