---
name: redslangc-release
description: Change redslangc or its Slang patches and ship it to Skathi — patch the Slang tree, publish the slang prebuilt, release redslangc, pin the new version in packages/cli/effects/redslangc.json and regenerate the effect artifacts. Use for any redslangc or Slang patch change, a redslangc release, or a redslangc pin bump in Skathi.
---

# redslangc: change, release, pin

`vendor/redslangc` is argon-chat/redslangc: the `redslang` crate (Slang statically linked, with
`patches/slang` applied) and the `redslangc` CLI. Skathi runs a pinned release binary, not the
submodule.

## 1. Patch Slang (only if Slang itself changes)

- The patches live in `patches/slang/*.patch`, applied in order to the Slang tag in
  `crates/redslang/build.rs` (`SLANG_VERSION`). Each patch says what it changes in its header.
- A local tree: `scripts/build-slang.sh` builds Slang with the patches applied. Build redslangc against
  it with `REDSLANG_SLANG_DIR=<out dir> cargo build --release -p redslangc --target <triple>`.
- Check that a patch still applies with `git -C <slang checkout> apply --check <patch>`.
- Patches are generic: redslangc has other users than Skathi. Prefer an extension point
  (an attribute alias, a reflection field) over behaviour only Skathi needs.

The patch set's hash names everything built from it:

```sh
cat patches/slang/*.patch | git hash-object --stdin | cut -c1-8
```

It appears in Slang's `VERSION` (`<tag>+redslang.<hash>`) and in the prebuilt release name
`slang-v<tag>-<hash>`.

## 2. Publish the Slang prebuilt (only after a patch change)

1. Merge the redslangc PR with the new patch set.
2. Run the `slang prebuilt` workflow by hand (`gh workflow run slang.yml -R argon-chat/redslangc`,
   input `tag`). It publishes `slang-v<tag>-<hash>` with a `SHA256SUMS`; existing archives are never
   replaced, and the `only` input adds a platform to an existing release.
3. In `crates/redslang/build.rs`, set `RELEASE_URL` to the new release and copy every sum into
   `PREBUILT`. Until this lands, CI fails to download the prebuilt (404 or checksum mismatch).

## 3. Release redslangc

1. Bump the version in the workspace `Cargo.toml`, add the `CHANGELOG.md` entry, document new flags or
   output in the README.
2. Run `cargo test` and `cargo deny check` (a yanked dependency fails `deny`; `cargo update -p <crate>`).
3. PR, merge, then push the tag `v<version>` on the merge commit. `release.yml` builds the archives for
   every target and attaches `SHA256SUMS`.

## 4. Pin it in Skathi

On a Skathi branch (see the `skathi-pr` skill):

1. `packages/cli/effects/redslangc.json`: `version`, `slang` (the `VERSION` string), `release`, and each
   asset's `file` and `sha256` from the release's `SHA256SUMS`.
2. Move the `vendor/redslangc` submodule pin to the release commit.
3. Regenerate the built-in effects. Their generated headers name the compiler version, so
   `shaders:check` fails after every pin change until they are regenerated:

   ```sh
   bun run shaders            # crates/sk-effects/generated + the copies in vendor/gpui renderer crates
   bun run shaders:check
   bun run runtime-shaders:check
   ```

   The copies under `vendor/gpui/crates/*/effects` change too: they go through a skathi-gpui PR first,
   and Skathi then pins that merge commit.

4. If CLI test fixtures embed compiler output, regenerate them with `SK_UPDATE_GOLDEN=1 bun run test`
   and read the diff.

To try an unreleased compiler, point `SK_REDSLANGC` (or `--compiler`) at a local build, or use
`bun scripts/shaders.ts --build-compiler`. Never pin a version that has no published release.
