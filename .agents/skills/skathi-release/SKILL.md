---
name: skathi-release
description: Cut a Skathi release — bump and tag the vendor crates (skathi-gpui, redjs), wait for crates.io, bump and tag Skathi, write the GitHub release notes, deploy the docs. Use when asked to prepare, cut, tag or publish a Skathi release, or when a release workflow failed.
---

# Release Skathi

A release request authorizes the whole release: the version bumps, the tags and the publishing. Carry
it through without stopping for a confirmation before each tag, and report failures as they come.
Don't run `scripts/package-crates.ts --vendor` locally first: the release workflow does that check.

The order below avoids reruns. A tag pushed too early can be deleted and re-created as long as nothing
was published from it.

## 1. Vendors

gpui is plain source in `vendor/gpui` and is published by Skathi's own release, at the version in
`vendor/gpui/Cargo.toml`. Two vendors are released from their own repositories first.

**redjs** (`vendor/redjs`, branch `master`), from its default branch, not from the PR commit Skathi may
still pin:

1. Replace the old version in the workspace `Cargo.toml` files, then `cargo update -w --offline`.
2. Commit `chore: release <v>`, push.
3. Annotated tag `v<v>` with message `redjs <v>`, push the tag.

Its Release workflow refuses a tag whose crates are not at that version. redjs keeps its own numbering
between releases; give it the release's version.

**skathi-taffy** (`vendor/taffy`, branch `vue-native`) keeps its own version and needs a release only
when the pinned commit differs from what crates.io has. `bun scripts/publish-crates.ts --tag v<v> --check`
says so, and names the crates that changed. Then bump its version, publish it from its repository, tag
it, and require the new version in `vendor/gpui`.

## 2. Wait for crates.io

The redjs Release run must be green. Skathi's Release begins with a "Vendor crates on crates.io" step
(the same `--check`) and fails at once if a vendor crate is missing or changed since it was published.

## 3. Skathi version commit

One commit, `chore: <v>`:

- the workspace version, and every `path =` dependency's `version` in `crates/*/Cargo.toml`,
  `vendor/gpui/Cargo.toml` and `tools/sk-aot/Cargo.toml`, the gpui and redjs versions included;
- every `packages/*/package.json`;
- `cargo update -w --offline` in the root and in `tools/sk-aot`, then `bun install`;
- the vendor submodule pins at their release commits;
- `draft: true` removed from the release post in `docs/`, if there is one, and its `date` set;
- in `docs/src/data`, no `unreleased: true` or `since: "Unreleased"` left on what this release ships.

Before tagging, inside `tools/sk-aot`: `cargo fmt --check` and `cargo metadata --locked --offline`.
Its release build starts with both, and neither runs in CI.

The devtools inspector is AOT-compiled only by the Release workflow (`scripts/aot/build-devtools.ts`),
so a break there first shows on the tag. To reproduce one locally: bundle with
`bun packages/cli/prod.ts apps/devtools/src/main.ts out.js`, wrap it with `nativeInput()` from
`packages/cli/aot/transform.ts`, and evaluate with `new Function("__SK_AOT_HOST__", code)`.

## 4. Tag

Annotated tag `v<v>`, message `Skathi <v>`, push it. The workflow builds sk-aot and the hosts, then
creates the GitHub release and publishes to crates.io, npm and nuget.org.

npm and nuget.org take the packages through trusted publishing, with no stored token. The `nuget` job
needs the repository variable `NUGET_USER`, the nuget.org profile that owns the trusted publishing
policy for `release.yml`. It pushes the `.nupkg` files of the GitHub release and skips the ones
nuget.org already has, so a failed run is re-run as it is.

## 5. Release notes

The workflow writes only a compare link. Draft the notes while it runs, then
`gh release edit v<v> -R argon-chat/skathi --notes-file <file>`:

- a one-paragraph summary;
- a link to the release post on skathi.land/blog;
- the install commands;
- the changelog grouped by area, with issue numbers;
- the Full Changelog compare link.

## 6. Docs

The Documentation workflow only checks the site. Deploy by hand with `bun run deploy` in `docs/`
(`wrangler deploy`, a few minutes of upload), when the maintainer asks for it.

## Windows shells

Git Bash child processes may not find `rustfmt`, `cargo` or `bun`. Prefix
`PATH="$HOME/.cargo/bin:$HOME/.bun/bin:$PATH"`; the pre-commit hook needs rustfmt, and `build.rs` and
`bun run test` need bun and cargo.
