---
title: Crash reports
label: Crash reports
description: The report a Skathi app writes when native code panics or crashes, where to find it, what it contains, and how sk symbolicate turns it into functions, files and lines.
section: Guides
group: Testing and shipping
order: 8.4
since: "0.15"
status: experimental
---

When native code in an app panics or crashes, the host writes a small text report: what happened, and the native stack as offsets into the executable. `sk symbolicate` turns the offsets back into functions, files and lines. Published executables carry no symbols, so the report is what tells you where a user's app failed.

A JavaScript error is not a crash and makes no report. Handle those in the app, or send them with [Sentry](/guides/sentry/).

## Where the reports are

The host keeps the last eight reports, `crash-1.txt` to `crash-8.txt`, in a `crashes` folder of the app's own data:

| System  | Folder                                        |
| ------- | --------------------------------------------- |
| Windows | `%LOCALAPPDATA%\<app>\crashes`                |
| macOS   | `~/Library/Application Support/<app>/crashes` |
| Linux   | `~/.local/share/<app>/crashes`                |

With `SK_DATA_DIR` or `Builder::data_dir`, the folder is `crashes` under that directory. The path of each new report is also printed to stderr as `[crash] report: …`. Nothing is sent anywhere: ask the user for the file, or read it in your own support flow.

## Read a report

**`sk symbolicate` is experimental.** Its options and output may still change between releases. The reports themselves need no command to read: the panic message and the system are plain text.

```sh
sk symbolicate crash-1.txt --symbols dist/release/.sk/symbols
```

It prints the report with names in place of offsets:

```
Skathi crash report 1
App: Hello 1.2.0
Host: Skathi 0.15.0 windows x86_64 no-devtools
OS: Windows 10.0.26100 (x86_64)
Build: 4f0c…
Time: 2026-12-22 14:03:11 UTC
Uptime: 42 s
Thread: 9120 main
Panic: already borrowed: BorrowMutError
At: crates/sk-app/src/js.rs:120:9

Native stack:
  11 sk_app::js::state (inlined) at crates/sk-app/src/js.rs:120
  11 sk_app::js::set_title at crates/sk-app/src/js.rs:131
  …

JavaScript stack:
  save at src/App.vue:31:7
```

- The symbols of the workload come from the Skathi release the report names. They are downloaded once and cached with the [workloads](/guides/packaging/); `sk prune` removes them.
- `--symbols` takes the `symbols` folder `sk publish` writes into the release's `.sk` folder. It holds the source maps of the app's script and its workers and, with [`--aot`](/guides/aot/), the functions of the native image. Keep it for every version you ship: it has to be from the same build as the report.
- For an executable of your own, an [embedder](/embedding/overview/) or a host built from a checkout, make a symbol file with Mozilla's [`dump_syms`](https://github.com/mozilla/dump_syms) from the PDB, the dSYM or the unstripped executable, and pass it with `--symbols host.sym`.

Signing, packaging, `"publishSingleFile"` and [`"trim"`](/sk-config/#trim) do not change which symbols belong to an executable. Skathi releases without symbols are named as such, and their offsets stay in the output.

## What a report contains

- The app's name, version and build; the Skathi version, system, architecture and workload.
- With `"trim"`, the features that were left out, as `Removed: webgpu, lottie`.
- The time, how long the app had been running, and the thread.
- For a panic: its message, the source file and line in Rust, and the JavaScript stack when a call from the app caused it.
- For a crash: the exception or signal, and the address it accessed.
- The native stack as module file names with offsets, and the id of each module.

It contains no environment variables, arguments or memory contents. Absolute paths in a panic message are replaced with `<path>`, and the user's home folder with `~`; URLs lose their credentials and query. The rest of the message is as the code wrote it, so read a report before you publish it.

## What is reported

- **A panic**, whether or not the app survives it. One place in the code is reported once per run, and at most four panics per run.
- **An access violation, illegal instruction, division by zero or stack overflow**, and an `abort()` of the engine's C++ code.
- **An [isolate](/guides/isolates/) in a process of its own** writes its report into the same folder.

A process that Windows ends at once, such as by a failed buffer check or Rust's `abort`, leaves no report of its own; the panic before a Rust abort does. On Linux, a stack overflow in native code usually leaves none either. On Windows on Arm and on systems other than Windows, macOS and Linux, the report has no native stack.

### In your own executable

An embedded Skathi reports panics and leaves the process's crash handling to you: it installs no exception filter and no signal handler. The reports go to the `crashes` folder of the app's data directory.
