---
name: vendor-fork-sync
description: Update Skathi's forked dependencies from upstream — skathi-gpui from zed, skathi-taffy from DioxusLabs/taffy, and the JavaScriptCore (Bun WebKit) build behind redjs and sk-aot. Use when asked to sync gpui with zed, bump taffy, or bump JSC/WebKit.
---

# Sync the vendor forks

Each fork changes through its own repo first; Skathi then pins it in a PR (see the `skathi-pr` skill).
After the fork's PR is merged, pin Skathi to the merge commit on the fork's default branch.

## gpui (vendor/gpui = argon-chat/skathi-gpui, branch `main`)

skathi-gpui is a `git filter-repo` of zed: `paths.txt` and the README in its root list the kept paths,
and a workspace (`Cargo.toml` pruned from zed's root, `Cargo.lock`, `rust-toolchain`) sits on top.

Upstream sync:

1. Clone zed-industries/zed and run `git filter-repo --paths-from-file <skathi-gpui>/paths.txt`. The
   filter is deterministic, so its commits match the fork's history.
2. In `vendor/gpui`: `git fetch <filtered clone> main && git merge FETCH_HEAD`.
3. Removals that exist only in the fork break on merges: gpui has no `strum`, `schemars` or
   `derive_more` by default. Upstream code using `EnumIter` and the like needs a hand-written
   replacement (as `CursorStyle::iter()` and `ImageFormat` have). macOS code cannot be compiled from
   Windows; macOS CI is the check.
4. The renderers' `build.rs` find `crates/sk-effects/generated` four levels up (or through
   `SK_EFFECTS_GENERATED_DIR`), so the submodule stays at `vendor/gpui`.

## taffy (vendor/taffy = argon-chat/taffy, branch `vue-native`, crate `skathi-taffy`)

gpui pins it `=<version>` from crates.io; Skathi's root `Cargo.toml` patches it by path.

1. `git fetch upstream --tags` (upstream = DioxusLabs/taffy) and merge the tag into `vue-native` with
   `Merge taffy v<x>: skathi-taffy <x>`. The usual conflict is the name/version in `Cargo.toml`.
   `cargo test` in the fork.
2. Push `vue-native` (the fork has no release workflow), then `cargo publish` from the fork. Publishing
   to crates.io needs the maintainer's yes each time.
3. Once it is on crates.io: in `vendor/gpui` set `version = "=<x>"` in the workspace `Cargo.toml`,
   `cargo update -p skathi-taffy`, PR to skathi-gpui. To test before publishing, run gpui's tests with
   `--config 'patch.crates-io.skathi-taffy.path="../taffy"'` and do not commit the lock that produces.
4. Skathi PR: the submodule pins, the root `Cargo.lock`, and the comment above `[patch.crates-io]` in
   the root `Cargo.toml`. `tools/sk-aot` does not depend on taffy.

## JavaScriptCore (redjs + sk-aot)

1. Pick a Bun `main` commit that is green on Buildkite
   (`gh api repos/oven-sh/bun/commits/<sha>/status`). Its `scripts/build/deps/webkit.ts` and
   `webkit.sha256` give the engine commit and archive hashes. Bun's `canary` tag is stale; don't use it.
2. Update redjs (`vendor/redjs`) to that engine and its prebuilt hashes; PR there.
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
