---
name: std-module
description: Build a new skathi:* standard-library module (or a large API) the agreed way — design document, independent design review, maintainer approval, implementation, independent implementation review, PR the maintainer merges. Use when asked to design or implement a skathi:* module or a comparable new platform API.
---

# A new skathi:* module

The flow has two gates owned by the maintainer: the design and the merge. Don't skip either.

## 1. Design document

Write the design as a shareable document (a Claude doc or artifact link), not a `.md` file in the repo:

- the JS surface: every function, class, event and error, with types;
- what lives in Rust and what (if anything) must be JS, per the "Web and platform APIs are Rust" rule
  in AGENTS.md;
- per-platform behaviour (Windows, macOS, Linux; IoT targets if relevant) and what is unsupported where;
- permissions, cancellation, resource lifetime, worker/thread behaviour;
- how it will be tested (unit, end-to-end in `packages/test`, hardware if any);
- a numbered list of open questions for the maintainer.

## 2. Design review

Have a separate agent, given the document and the code it touches (not your conclusions), review the
design. Fold in what holds up; note what you rejected and why.

## 3. Maintainer approval

Send the reviewed design to the maintainer with the open questions. Do not start implementing before
they approve it.

## 4. Implementation

Implement exactly the approved design; a deviation found on the way goes back to the maintainer. Large
modules may be split into several PRs (core first, then the rest), each one complete and tested.

## 5. Implementation review

A separate agent reviews the diff against the design. Fix real findings before opening the PR.

## 6. PR

Open the PR (see the `skathi-pr` skill), then:

- wait for CodeRabbit's review, fix the real findings, reply to and resolve every thread, and say which
  findings you left and why;
- wait for CI to be green on every platform (code for other platforms cannot be compiled locally on
  Windows, so CI is its first build);
- show the PR to the maintainer and wait. The maintainer merges; don't merge it yourself.

Then the next module.

## Public text

Docs, changelog and comments describe what the module does. Caveats about what has not been tried
(on a device, on a platform) go to the maintainer, not into public text.
