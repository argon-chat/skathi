---
name: vendor-fork-sync
description: Update Skathi's taffy fork or its JavaScriptCore (Bun WebKit) and sk-aot pins, including the mini runtime ABI and compatibility checks.
---

# Sync the vendor forks

Each fork changes through its own repo first; Skathi then pins it in a PR (see the `skathi-pr` skill).
After the fork's PR is merged, pin Skathi to the merge commit on the fork's default branch.

## taffy (vendor/taffy = argon-chat/taffy, branch `vue-native`, crate `skathi-taffy`)

Skathi's root `Cargo.toml` pins taffy for gpui and patches it by path.

1. `git fetch upstream --tags` (upstream = DioxusLabs/taffy) and merge the tag into `vue-native` with
   `Merge taffy v<x>: skathi-taffy <x>`. The usual conflict is the name/version in `Cargo.toml`.
   `cargo test` in the fork.
2. Push `vue-native` (the fork has no release workflow), then `cargo publish` from the fork. Publishing
   to crates.io needs the maintainer's yes each time.
3. Once it is on crates.io, update the submodule pin and the exact taffy version in Skathi's root
   `Cargo.toml`. Run `cargo update -p skathi-taffy` and include `Cargo.lock` in the Skathi PR.

## JavaScriptCore (redjs + sk-aot)

1. Pick a Bun `main` commit that is green on Buildkite
   (`gh api repos/oven-sh/bun/commits/<sha>/status`). Its `scripts/build/deps/webkit.ts` and
   `webkit.sha256` give the engine commit and archive hashes. Bun's `canary` tag is stale; don't use it.
2. Update redjs (`vendor/redjs`) to that engine and its prebuilt hashes; PR there. Then push a tag
   `webkit-slim-<first 12 of the engine>-1` in redjs and set `slim.*` in `pins.txt` from the release's
   `SHA256SUMS`; until then embedders download the full archives.
3. No-JIT inventories: `bun scripts/aot/no-jit.ts --write` (with `--remove JIT,WebAssembly,Interpreter`)
   for Windows. macOS inventories can be produced from Windows with `--platform macos-arm64` after the
   new macOS AOT prebuilt is placed in `vendor/redjs/prebuilt/bun-webkit-macos-arm64`.
4. ICU: the `icu.root.*` pins change whenever Bun recompresses its ICU data, even with identical
   content. Decompress the items (zstd frame + `bun_icu_zstd_dict`) and compare before re-pinning.
   Linux `libicudata.a` can be streamed out of the tarball with `tar --wildcards`.
5. sk-aot's `unlinked.rs` is regenerated from the MSVC link's unresolved-symbol list. Bun's
   `extern "Rust"` symbols appear as `<crate>.<name>` (the macro takes `name @ crate`). macOS may need
   extra ones (weak definitions ld64 skips), which only the dispatched sk-aot workflow shows:
   `gh workflow run sk-aot.yml -R argon-chat/skathi --ref <branch>`.
6. Worker/worklet AOT images that "cannot be placed beside the app's image" point at a placement bug;
   a fresh `SK_AOT_CACHE_DIR` per launch reproduces those.

### Mini runtime on Windows x64

Mini runs the same native images without linking JSC. Treat the image ABI as part of each
engine or frontend bump, even when the image version stays the same.

1. Match `packages/cli/aot/toolchain.lock.json` to the Bun frontend, redjs engine pin, archive
   hashes and the new builtin table. Check `BUN_WEBKIT_DIR` before using an override. Run
   `bun tools/sk-aot/setup.ts` from the SDK, then `cargo build --release --target x86_64-pc-windows-msvc`
   from `tools/sk-aot`. Resolve pin, receipt or schema mismatches at their source.
2. From the SDK run `bun scripts/aot/mini-abi.ts`. Review the generated diff in
   `crates/sk-mini-runtime/src/aot/abi.rs`. Change the generator and Rust references together.
   The frontend's `aot_builtin_table.json` supplies builtin IDs. WebKit's builtin names can
   have different IDs. Check the runtime operation order, reserved traps, thunk, pointer slots,
   raw front ends and throwing signatures against the pinned headers.
3. Compare changed declarations and layouts against the corresponding WebKit revision.
   Check the x64 calling convention, result registers, instance offsets, cell headers,
   compressed fields, stack maps and suspended frames. Update `aot.rs`, `aot/layout.rs`,
   `aot/cell.rs` and the affected entry handlers as needed. Verify GC ownership across callbacks.
   Bind new classes with `#[skathi_macros::aot_class(...)]` or the host's redjs `ClassSpec`.
4. Run these checks in PowerShell from the SDK. The compiler-dependent tests are ignored
   by a plain cargo test. The table test catches missing entries, while compiled fixtures
   exercise the calling convention and results.

   ```powershell
   bun scripts/aot/mini-abi.ts --check
   $env:SK_AOT_COMPILER = (Resolve-Path tools/sk-aot/target/x86_64-pc-windows-msvc/release/sk-aot.exe).Path
   $env:SK_GC_STRESS = '1'
   cargo test --target x86_64-pc-windows-msvc -p sk-mini-runtime --features mini --lib -- --include-ignored
   cargo test --target x86_64-pc-windows-msvc -p sk-app --no-default-features --features mini,audio,storages --lib -- --include-ignored
   cargo build --target x86_64-pc-windows-msvc -p sk-app --no-default-features --features mini,audio,storages
   $env:SK_MINI_HOST = (Resolve-Path target/x86_64-pc-windows-msvc/debug/sk-app.exe).Path
   $env:SK_TEST_ARTIFACTS_READY = '1'
   bun test packages/test/specs/mini-starters.spec.ts
   bun test packages/test/specs/mini-devtools.spec.ts packages/test/specs/mini-scripts.spec.ts
   ```

   `SK_TEST_ARTIFACTS_READY` preserves other runs' scratch directories in `.sk-test-artifacts`.
   The script test needs the matching `skimage.dll` beside the workload or in the SDK release output.

5. Recompile app, worker and audio worklet images with the matching compiler. Check a worker
   message round trip and rendered audio samples. Compare `invariant` and `full` dates and
   numbers in separate processes because ICU chooses its data once. Inspect the host link map
   for JavaScriptCore objects and verify that the mini payload contains no source or bytecode.
   Report gaps in behavior separately from registered entries. Never fill a new slot with
   a placeholder to make the count pass.
