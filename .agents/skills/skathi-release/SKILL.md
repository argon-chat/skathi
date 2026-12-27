---
name: skathi-release
description: Cut a Skathi release — release redjs and taffy when needed, wait for crates.io, bump and tag Skathi, write the GitHub release notes, deploy the docs. Use when asked to prepare, cut, tag or publish a Skathi release, or when a release workflow failed.
---

# Release Skathi

A release request authorizes the whole release: the version bumps, the tags and the publishing. Carry
it through without stopping for a confirmation before each tag, and report failures as they come.
Don't run `scripts/package-crates.ts --vendor` locally first: the release workflow does that check.

The order below avoids reruns. A tag pushed too early can be deleted and re-created as long as nothing
was published from it.

## 1. Vendors

The root workspace publishes gpui with Skathi. Release changed vendors from their own repositories
first, then update their submodule pins and dependency requirements in Skathi.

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
it, and require the new version in the root `Cargo.toml`.

## 2. Wait for crates.io

The redjs Release run must be green. Skathi's Release begins with a "Vendor crates on crates.io" step
(the same `--check`) and fails at once if a vendor crate is missing or changed since it was published.

## 3. Skathi version commit

First look for known vulnerabilities: CI checks only the root `Cargo.lock`, and GitHub's alerts do not
read `bun.lock`.

```sh
bun audit
cargo deny --manifest-path tools/sk-aot/Cargo.toml check advisories
```

`bun audit fix` and `cargo update --manifest-path tools/sk-aot/Cargo.toml -p <crate>` take what the
declared ranges allow. A critical or high one that is left in a package we ship (`bun audit --prod` leaves
out the dev dependencies) goes to the maintainer before the tag.

Run `bun run version <v>` from the root, then `cargo fmt --check` in `tools/sk-aot`.
Remove `draft: true` and set the date on the release post, if any. Clear `unreleased: true`
and replace `since: "Unreleased"` for shipped entries in `docs/src/data`. Commit as `chore(release): <v>`.

Land it on master, then start CI by hand (`gh workflow run ci.yml -R argon-chat/skathi --ref master`): only a
manual run drives every gallery template whatever changed. Tag when it is green and its `headSha` is the release
commit.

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
