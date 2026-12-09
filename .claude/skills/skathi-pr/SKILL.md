---
name: skathi-pr
description: Land a Skathi change on master the way the repo expects — branch, clean staging, signed commit, the CI checks run locally, a PR through the merge queue, every CodeRabbit thread answered and resolved. Use whenever a change in argon-chat/skathi (or its vendor submodules) is to be committed, pushed or merged.
---

# Land a change in Skathi

Master is protected: a squash merge queue, required signatures, no force-push, and one required check,
`CI passed`. Admins can bypass it, which is exactly how a stray `git push` lands unreviewed on master.
Changes go through a branch and a PR.

## 1. Branch

```sh
git branch --show-current          # never commit on master
git switch -c <type>/<topic>       # e.g. fix/css-grid-gap
```

Check again before every later commit and push: someone may have switched the shared checkout to
master in the meantime. Push with an explicit refspec, never a bare `git push`:

```sh
git push -u origin <branch>
```

## 2. Stage only what is yours

The checkout is often shared with other agents and people who have uncommitted work in it.

- `git status --short`, and look at every `??` file before staging it. No `git add -A`; use
  `git add -u` plus explicit new paths.
- `git diff <file>` before committing a file you edited. If it has hunks that are not yours, stage only
  yours (`git diff <file>` → keep your hunks → `git apply --cached`). `git commit --only <path>` takes
  the whole working-tree file, foreign hunks included.
- `Cargo.lock`: any cargo run picks up uncommitted manifest edits in submodules. Read every lock hunk
  and keep only those that match committed manifests; CI builds with `--locked` against the
  committed submodules.

## 3. Commit

- Message `type(scope): summary`; the body explains the change (no `.md` notes in the repo).
- Signed (`git commit -S`); verify with `git verify-commit HEAD`, using the same `gpg.program` that signed.
- Rust is formatted by `cargo fmt` (or `rustfmt --edition 2024 --style-edition 2024 <files>`), the rest
  by `bun fmt`.

## 4. Run CI's checks first

Run what the touched area's CI jobs run, before pushing. For JS/CLI/shader changes, the JS job:

```sh
bun run typecheck            # needs Node on PATH
bun run shaders:check        # also after any redslangc pin change: generated headers name its version
bun run runtime-shaders:check
bun run test
bun fmt --check
bun run preludes:check
```

For Rust: `cargo test --target <triple> -p <crate>` for the crates touched, `cargo fmt --check`, and
`cargo deny check licenses` after a new dependency. macOS/Linux-only code cannot be compiled from
Windows; the PR's CI run is its first check, so never call such a PR ready before that run is green.

## 5. PR and merge queue

```sh
gh pr create -R argon-chat/skathi --base master --head <branch> --title "<type(scope): summary>" --body-file <file>
```

- Queue with `gh pr merge <n> -R argon-chat/skathi --squash --auto` once it is approved (or when the
  maintainer says so). Squash is what keeps master's commits signed when contributors' are not; an
  `--admin --merge` of unsigned commits puts them on master unsigned.
- Docs-only PRs get no CI (paths-ignore), so they cannot enter the queue; they need an admin
  `--admin --squash`.
- A new CI job must be added to `passed.needs` in `.github/workflows/ci.yml`. Renaming the `CI passed`
  job leaves the queue waiting until the ruleset is updated.

## 6. Review threads

CodeRabbit reviews every push. After each push, list the PR's review threads again, and for each
unresolved one either fix it or decide it does not apply; reply with the fixing commit or the reason,
then resolve it:

```sh
gh api graphql -f query='query($o:String!,$r:String!,$n:Int!){repository(owner:$o,name:$r){pullRequest(number:$n){reviewThreads(first:100){nodes{id isResolved comments(first:1){nodes{path body}}}}}}}' -F o=argon-chat -F r=skathi -F n=<n>
gh api graphql -f query='mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{isResolved}}}' -F id=<thread id>
```

Report the PR as ready only with CI green and zero unresolved threads.

## Submodules

`vendor/gpui`, `vendor/redjs`, `vendor/redslangc` and `vendor/taffy` are their own repos. Change them
through a PR there first, then pin Skathi. After a submodule PR is merged, re-pin Skathi to the merge
commit on the submodule's default branch, not to the PR branch head.

In a worktree, never run `git submodule update`: it rewrites `core.worktree` in the shared submodule
configs and breaks the main checkout. Move a worktree's submodules with
`git -C <worktree>/<submodule> checkout <gitlink hash>` instead.
