---
title: Scripting the app from outside
label: Scripting and agents
description: Drive a running app from the command line with sk ctl, the protocol the inspector itself uses. Read the tree, click, type, evaluate, record frames and take screenshots from scripts, tests and coding agents.
section: Devtools
order: 8
---

`sk ctl` sends one command to a running app and prints the reply as JSON. It uses the same local protocol as the native inspector. You can run commands from a terminal, test or coding agent without opening the inspector window.

## One command, one answer

Start the app with `sk dev`, then, from the same folder:

```bash
bunx sk ctl text "button.primary"
```

```json
{
  "id": 1043,
  "text": "Count up · 3",
  "source": "textContent"
}
```

Run from the app's folder, it finds the app `sk dev` is running there by itself (`dist/.sk-dev`). Elsewhere, pass `--dist <app>/dist/.sk-dev`. For an app built with `sk build`, pass `--app <name>` with the `name` from `sk.config.json`; it attaches to the newest running copy. `--window <id>` addresses a pop-out window: the `windows` command lists them, and `<SkWindow>`'s `open` event gives the id.

By default the CLI prints the reply’s `data`. Pass `--json` to include the full response. The exit code is 0 on success and 1 on failure, including when an `eval` expression throws. The default timeout is 10 seconds. Change it with `--timeout <ms>`.

## A loop an agent can run

With a selector, `click` and `mouse` scroll each enclosing scroller just far enough to reveal the element, then target the centre of its visible box. Hidden, zero-size or covered targets return an error. Pass `--x` and `--y` to `mouse` instead to act at a window coordinate without scrolling.

`click` sends `mousedown`, `mouseup` and `click` to the selected element. It uses pointer focus, so a button loses its `:focus-visible` ring and a text field keeps it. The `focus` and `key` commands use keyboard focus. To exercise hover and the full pointer dispatch, use `mouse` with `--kind move` or `--kind click`.

```bash
bunx sk ctl click "button.primary"
bunx sk ctl text "button.primary"          # "Count up · 4"
bunx sk ctl logs                           # anything new in the console?
bunx sk ctl screenshot shot.png            # what does it look like now?
```

`key` and the MCP tool `sk_key` send a press (down then up) with a US physical code by default. To hold a key on another layout, send `{"key":"ц","code":"KeyW","action":"down"}`. Send the same down with `"repeat":true` for each repeat, then use `"action":"up"` to release it. The CLI accepts `--code KeyW`, `--action down` or `--action up`, and `--repeat`.

`screenshot` captures the window's client area without raising or focusing it; pass `--backend print_window` for the whole window with its backdrop composited in. `logs` returns a cursor, `next`; pass it back as `--since` to get only the lines after it.

When a check fails, the same script finds out why, the way you would in the inspector:

```bash
bunx sk ctl rules "button.primary"         # the matched rules, as in the Elements tab
bunx sk ctl styles "button.primary"        # the computed values
bunx sk ctl eval "localStorage.getItem('note')"
bunx sk ctl net                            # the requests, as in the Network tab
```

When that is not enough, [`debug`](/devtools/debugger/) stops the app at a line and shows its variables there.

## What it can do

| Area                    | Commands                                                                                    |
| ----------------------- | ------------------------------------------------------------------------------------------- |
| Elements                | `tree`, `query`, `text`, `styles`, `rules`, `highlight`, `pick`                             |
| Editing                 | `style-set`, `style-toggle`, `dom-edit`, `force-state`                                      |
| Components and issues   | `components`, `issues`                                                                      |
| Input                   | `click`, `focus`, `type`, `ime`, `key`, `mouse`, `pen`, `touch`, `pinch`, `scroll`, `wheel` |
| Drag and drop           | `drag-files`, `drag-document`                                                               |
| JavaScript              | `eval`, [`debug`](/devtools/debugger/), `complete`, `logs`, `stack`, `sources`, `isolates`  |
| Network                 | `net`, `net_detail`, `net_frames`, `net_conditions`, `net_har`, `net_cache`                 |
| Storage                 | `storage`, `indexeddb`, `idb-edit`, `clear-data`                                            |
| Performance and memory  | `perf`, `trace`, `mem`, `allocations`, `heap`                                               |
| Windows                 | `windows`, `screenshot`, `raise`                                                            |
| Rendering and emulation | `effects`, `emulate`, `media`, `rendering`                                                  |
| Runtime                 | `ping`, `dialog`, `permissions`, `power`, `awake`                                           |

Run `bunx sk ctl --help` for the arguments and options. The `power` command lists system power holds. The `awake` command reports what keeps the app drawing. What `awake`, `emulate`, `rendering` and `net_conditions` set belongs to the connection that requested it. Add `--hold` to keep `sk ctl` connected, and what it set in place, until you press Ctrl+C:

```sh
bunx sk ctl emulate --dpr 2 --hold
bunx sk ctl rendering paint meter --hold
```

## Find a leak from a script

`heap` takes the [heap snapshots](/devtools/performance/#heap-snapshots-what-is-holding-javascript-objects) of the Memory panel. Each command prints JSON:

```bash
bunx sk ctl heap take                      # {"id":1, "pauseMs":98, ...}
bunx sk ctl click "button.open-chat"       # use the feature
bunx sk ctl heap take                      # {"id":2, ...}
bunx sk ctl heap summary --base 1          # what changed since snapshot 1, by constructor
bunx sk ctl heap objects ChatMessage --base 1   # the new instances, each with its node id
bunx sk ctl heap retainers 44763           # the paths that keep one of them alive
bunx sk ctl heap summary --detached        # elements in no window, by tag
bunx sk ctl heap clear
```

`take` also accepts a worker or isolate, such as `worker:1`; `sk ctl sources` lists them. The other commands read the newest snapshot unless you pass `--snapshot`. The app holds up to eight snapshots until `clear`, and they take memory in the app while they are there.

The output names property keys and the string keys of a `Map`, which can be tokens or addresses. Read it before you paste it into an issue or a build log.

## Follow updates over TCP

For a live feed, read `port` and `token` from the app's `devtools.json` in its slot. Connect to `127.0.0.1` on that port. The native inspector and `sk ctl` use newline-delimited JSON. Send one object per line, including the token on each request.

```json
{ "id": 1, "token": "<token>", "sub": ["logs", "perf"], "since": 0 }
```

The reply echoes `id` and reports the protocol version and features. Lines with `"event":"logs"` or `"event":"perf"` arrive on the same connection. Keep the log batch's `next` cursor to resume with `since`. Sending another `sub` replaces the list of streams. Send an empty list to stop them all.

Protocol 2 also supports `tree`, `windows`, `net`, `status`, `pick`, `components` and `issues`. The tree starts with a snapshot followed by changes. The `components` and `issues` events tell you when to request fresh data with the corresponding command. An app that lists the feature `debug` also has a stream of that name, for [pauses and breakpoints](/devtools/debugger/#for-your-own-client). If you receive `"event":"resync"`, subscribe again to get a fresh snapshot.

## Running beside someone at work

An agent that runs the app on a developer's machine should not pull windows in front of them. `SK_WINDOW_FOCUS=never` keeps the app's window from taking the foreground, and `SK_DEVTOOLS_RAISE=off` keeps a second F12 or `appDevtools.open()` from bringing the inspector forward. The [testing guide](/guides/testing/#running-without-taking-over-your-desktop) lists the rest.

## As an MCP server

In a clone of the Skathi repository, `packages/cli/devtools/mcp.ts` serves the same commands over the Model Context Protocol, one tool per command named `sk_<command>`, for agents that prefer tools to a shell:

```bash
bun packages/cli/devtools/mcp.ts --dist <app>/dist/.sk-dev
bun packages/cli/devtools/mcp.ts --app <name>
```

It reads the app's handshake again on every call, so restarting the app does not need a restart of the server. It is not part of the npm package; `sk ctl` is.

## Tests

The [end-to-end testing](/guides/testing/) package drives the app over the same protocol, with the same real input, from `bun test`.
