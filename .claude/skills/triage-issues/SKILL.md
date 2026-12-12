---
name: triage-issues
description: Triage argon-chat/skathi GitHub issues — find new and reopened-by-comment ones, check them against master and the code, label them, report a TL;DR with a verdict per issue to the owner, and post replies or close once decided. Use when asked to look at, answer, label or sort the Skathi issues.
---

# Triage Skathi issues

The reporters are mostly experienced embedders porting real apps. They test on a specific commit, measure carefully and propose fixes. Read every issue to the end before judging it.

## 1. Gather

```sh
R=argon-chat/skathi
gh issue list -R $R --state open --limit 50 --json number,title,updatedAt,labels,comments
# closed issues with activity after closing: reporters confirm fixes or report leftovers there
gh issue list -R $R --state closed --limit 30 --json number,title,updatedAt,closedAt \
  --jq '.[]|select(.updatedAt > .closedAt)|"#\(.number) \(.title)"'
gh issue view <N> -R $R --comments
```

## 2. Check before judging

- **Tested commit vs master.** Note the commit the reporter tested. If it is older than master, check whether a later commit already fixed it with `git log <their-commit>..origin/master`.
- **Verify claims in the code.** Read the files and lines they cite before you agree or disagree. Never answer from memory.
- **Reproduce cheaply where possible.**
  - CSS and `sk check`: copy `packages/cli/test/fixtures/check-css` into the scratchpad, put the repro in `src/main.css`, then run `bun packages/cli/cli/sk.ts check <dir>`.
  - Rust: run a unit test.
  - Don't drive the desktop or open windows.
- **Name the cause.** Decide which it is:
  - a Skathi bug;
  - a documented limit;
  - by design;
  - the reporter's environment, e.g. a driver frame limiter (#26);
  - a request for a feature.

## 3. Label

Every issue gets labels from the repo's taxonomy (`gh label list -R $R`):

- **Exactly one `type:`.** `bug`, `perf`, `feature`, `docs`, `question`, `security` or `epic` (a larger feature tracked through sub-issues or a checklist). GitHub's default `bug` and `enhancement` are not part of the taxonomy: replace them with the `type:` label.
- **One or more `area:`.** `surface`, `css`, `cli`, `rendering`, `layout`, `text`, `input`, `window`, `runtime`, `embedding`, `media`, `audio`, `webgpu`, `devtools`, `aot`, `packaging`, `std` (the `skathi:*` modules), `isolator` (`skathi:isolator`: plugin isolates, grants, levels), `vue`, `svelte` or `templates`.
- **A missing area.** When an issue belongs to a part of Skathi that has no `area:` label and more issues of that kind are likely, create the label, in the same colour and with a one-line description, and add it to the list above:

  ```sh
  gh label create "area: <name>" -R $R --color c5def5 --description "<what it covers>"
  ```

  Tell the owner which labels you created. A one-off topic takes the nearest existing area instead.

- **`platform:`.** Only when the issue is platform-specific.
- **`edition: iot`.** For issues that belong to Skathi IoT.
- **`status:` and outcome labels.**
  - `status: confirmed` when the bug is reproduced or verified in code.
  - `status: needs repro` when it isn't.
  - `status: fixed in master` once the fix is pushed but not released.
  - `status: blocked upstream` when it waits for a change in a dependency.
  - `wontfix`, `invalid` or `duplicate` when they apply.

```sh
gh issue edit <N> -R $R --add-label "type: bug,area: css"
```

## 4. Report to the owner first

Write in Russian, one block per issue:

- the TL;DR;
- whether it is a bug, and how sure you are, with the file and line;
- what fixing it involves;
- a recommendation: fix now, a later version, wontfix, or just answer.

Also list the leftovers that reporters mention in the comments of closed issues. They are often small real bugs (e.g. `getComputedStyle` on an SVG shape in #23).

Don't promise work in a reply before the owner decides. Features, new APIs, behaviour changes and wontfix are the owner's call. Pure questions and confirmations of facts can be answered directly.

Known scope decisions (don't propose these, and answer in line with them):

- `sk check` checks declarations as written. Values arriving through `var()` are the runtime log's job (#30).
- `-webkit-` mask longhands are ignored on purpose; the warning next to an unprefixed twin stays.
- Never: React, accessibility, CSS filter functions beyond the supported ones, `float`, RTL, inline formatting context (line boxes).
- A cost/benefit wontfix is fine when the fix puts always-on machinery in critical code for a "nice to have" (#25).

## 5. Reply and close

- **Style.** Replies are in English, plain and factual, and as short as the content allows. Name the fix commits. Quote the reporter's own numbers back when that helps. No thanks-paragraphs, no @-mentions.
- **Wontfix replies.** Say concretely what fixing it would cost and why that isn't worth it, and say what case would change the decision.
- **No heredocs.** Write the reply to a file in the scratchpad, then post it:

  ```sh
  gh issue comment <N> -R $R -F <file>
  gh issue comment <N> -R $R --edit-last -F <file>   # correct your last reply
  gh issue close <N> -R $R -r completed              # or -r "not planned"
  ```

- **Fixed:** add `status: fixed in master` and close as completed.
- **Awaiting the reporter's measurement:** keep it open and say what data would settle it.
- **Reporter's environment or invalid:** close it once the reporter agrees, or when it's clear from the evidence.

## 6. Hand fixes to Codex

When the owner sends issues to Codex, write the brief in Russian to the scratchpad, e.g. `codex-issues-<numbers>.md`. For each issue it includes:

- the TL;DR with file:line pointers;
- the agreed direction, and what stays a warning;
- the tests that must catch it.

It ends with the repo rules:

- own commits only, staged per hunk when a file has foreign WIP;
- signed commits;
- push allowed once tests pass: vendor repos (redjs, skathi-gpui) first, then skathi master; no force-push, no version bumps, no tags, never the argon.shell root;
- after the push Codex replies on the issue itself (English, style of step 5, commits named), labels `status: fixed in master` and closes when complete, or keeps it open asking the reporter for the measurement that settles it;
- `type(scope): summary (#N)`;
- minimal comments, no generated `.md` files;
- no version marks in docs ("(since 0.7)", "Since 0.7, …").

Codex's report lists the commits, what was verified where, and the link to its reply. Spot-check pushed commits (signatures, Cargo.lock hunks) afterwards.
