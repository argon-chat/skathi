---
name: skathi-verify
description: See a change working in the running Skathi app, or find out why it does not — start the app, read the element tree and computed styles, click and type, read the console, take a screenshot, all from the shell with sk ctl. Use after a visible or interactive change, when asked to check, debug or screenshot the app, and when an element does not look or behave as written.
---

# Check the running app

`sk ctl` sends one command to the running app and prints the reply as JSON. It is the inspector's
own protocol, so it sees what F12 sees, and its input runs the app's own handlers. Nothing here
moves the mouse or types into other windows.

## 1. Start the app

Start `sk dev` in the background from the app's folder, with the variables that keep it from taking
the foreground of whoever is at the machine:

```sh
SK_WINDOW_FOCUS=never SK_DEVTOOLS_RAISE=off bunx sk dev
```

In PowerShell, set `$env:SK_WINDOW_FOCUS = "never"` and `$env:SK_DEVTOOLS_RAISE = "off"` first. If
`sk dev` is already running in this folder, use it; an edit to a component, a stylesheet or a shader
reloads in place.

Wait until it answers:

```sh
bunx sk ctl ping
```

Run from the app's folder, `sk ctl` finds that app by itself. The exit code is 0 when the app
answered `ok` and 1 otherwise, and a reply that does not come in 10 seconds is a failure.

## 2. Act, then look

```sh
bunx sk ctl tree                          # the element tree
bunx sk ctl query "button.primary"        # does it exist, where is it
bunx sk ctl click "button.primary"        # runs the handlers of that element
bunx sk ctl mouse "button.primary"        # a real pointer event: hit test, z-order, :hover
bunx sk ctl type "input.title" "Hello"
bunx sk ctl key Enter
bunx sk ctl text ".status"                # what it says now
bunx sk ctl logs                          # the console, with errors and advisories
bunx sk ctl screenshot shot.png           # what it looks like
```

`logs` returns a cursor, `next`; pass it back as `--since` to read only what came after. Read the
screenshot: a tree that looks right can still paint wrong.

`click` and `text` want one match: add `--index N` when a selector matches several. `bunx sk ctl
--help` lists every command with its options.

## 3. When it is wrong

| Symptom                               | Ask                                                                             |
| ------------------------------------- | ------------------------------------------------------------------------------- |
| A style does not apply                | `rules <selector>` for the matched rules, `styles <selector>` for the computed values. Then `sk check`: the property or value may be one the renderer drops |
| A click does nothing                  | `logs` for an error or a "handler will never fire" advisory; `mouse <selector> --kind click` to see whether a real pointer reaches it or something else is on top |
| Text or state is stale                | `eval "<expression>"` to read the app's own state                               |
| A request fails                       | `net`, then `net_detail` for one request                                        |
| Something is slow                     | `perf`, or `trace` to record frames; `mem` and `allocations` for memory         |
| A pop-out window                      | `windows` lists them; pass `--window <id>` to any command                       |
| A shader effect                       | `effects` lists effects and the elements using them, `effects set --node N --value '<effect>(…)'` tries a value live |

An advisory in the console names what is unsupported and what to use instead. Fix its cause; do not
report the change as working while the console has one that the change produced.

## 4. Report what was seen

Say what was checked and what the app answered: the text read back, the screenshot looked at, the
console clean or not. If the app could not be started here (no desktop session, no graphics), say
that the change was not run, and what `sk check` and the type checker said.

Stop the `sk dev` you started when the work is done.

## Reference

- https://skathi.land/devtools/scripting.md: every `sk ctl` area and how it finds the app.
- https://skathi.land/guides/testing.md: the same protocol from `bun test` with `@skathi-native/test`,
  for a check worth keeping.
