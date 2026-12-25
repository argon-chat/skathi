---
title: Debugging JavaScript
label: Debugger
description: Stop a running app at a line, step through it, look at its variables and change them, from a terminal, a script or a coding agent with sk ctl debug.
section: Devtools
order: 10
since: "0.15"
---

`sk ctl debug` stops the app's JavaScript at a line and shows what is there: the call stack, the variables, the exception. It works on a window started with `sk dev`, and on a packaged app that has the devtools. The debugger runs on Windows and macOS. In the inspector it is the [Sources](/devtools/sources/) panel.

## Stop at a line

Set a breakpoint, make the app run the line, and wait for the pause:

```bash
bunx sk ctl debug break src/cart.ts:18
bunx sk ctl click ".checkout"
bunx sk ctl debug wait
```

```text
paused (1, breakpoint 1) in checkout at src/cart.ts:18:17
    const total = sum(order.items);
breakpoint 1  src/cart.ts:18:17
```

With `sk dev`, lines are those of your `.ts`, `.vue` and `.svelte` files. `debug source` prints a file as the app loaded it:

```bash
bunx sk ctl debug source src/cart.ts --limit 30
bunx sk ctl debug source                   # around the selected frame, during a pause
```

A module is named by its path from the folder `sk dev` runs in, its absolute path, or the end of its path if no other module ends the same way. `debug scripts` lists what has loaded. A breakpoint may come before its module: it waits for it.

| Command                                 | What it does                                                             |
| --------------------------------------- | ------------------------------------------------------------------------ |
| `debug break <place>`                   | Stops there. A place is `<module>:<line>` with an optional `:<column>`   |
| `debug break <place> --if "n > 3"`      | Stops only where the expression is true                                  |
| `debug break <place> --log '"n is", n'` | Prints the expressions to the console and never stops                    |
| `debug unbreak 2`, `debug unbreak`      | Removes one breakpoint, or all of the session                            |
| `debug exceptions uncaught`             | Stops where an exception nobody catches is thrown; also `all` and `none` |
| `debug pause`                           | Stops at the next statement that runs                                    |
| `debug enable`                          | Stops at `debugger` statements only                                      |
| `debug`                                 | Says whether the app is paused, and lists the breakpoints                |

A command that leads to a pause, such as the `click` above, says so at once and exits with 0. Its own result follows after the resume, in the output of `debug`.

### Stop before an element changes

When you see an element change and do not know what does it, name the element, by a selector or by `--node <id>`:

```bash
bunx sk ctl debug break ".total" --on children
bunx sk ctl debug wait
```

```text
about to change: children of p.total (node 23)
paused (1, breakpoint 1) in show at src/cart.ts:31:15
```

| `--on`       | Stops before                                                                                      |
| ------------ | ------------------------------------------------------------------------------------------------- |
| `children`   | A child is added, removed or moved, or the element's text changes                                 |
| `attributes` | An attribute gets another value, `class` and `style` among them                                   |
| `removal`    | The element leaves its parent, or goes along with an element around it. A new order is no removal |

- The app stops before the change, so the page is still as it was.
- The selected call is the nearest one of your own code, and steps start there. Vue and Svelte update the page after your code has run: then the calls are those of the framework, and a breakpoint at the line that sets the state tells more.
- An element that is gone does not come back: `v-if` makes a new one. The breakpoint then says so, and stops no more. After `location.reload()` it looks for its element again, by a selector it made for it.
- A write that leaves the value as it was is no change.
- Changes from the inspector do not stop.

### Which place a line is

- A line without code of its own, such as a comment or a type, stands for the next one that has some. A line inside a longer statement stands for that statement.
- A template line stops in what the compiler made of it. A line with `@click` or `onclick` stops in the handler, one with text where the component renders it, and one with two handlers in both. Add a column to choose one.
- The answer names every place that was found, or says that nothing in the file can stop there.

### Edits while you debug

A breakpoint moves with its line when a hot update changes the file. If the line is gone, or it is not clear which one it became, the breakpoint stays without a place, and `debug` says so.

A paused app keeps the version it runs. The stack and `debug source` show that version, with a note that the file was edited since. The new version loads after the resume, and the breakpoint is in it.

### Code without a source map

A package has none. There, lines are those of **the code the app runs**, after the compiler, and so they are in a module whose map is missing; each place then says why. `--generated` with `break`, `source` and `step to` uses those lines where there is a map too.

### A packaged app

`sk build` and `sk publish` write the source maps of the app and its workers to `.sk/symbols` in the output folder and never into the app. Started from that folder, the app finds them, and you debug in your own files.

`sk publish` shortens names. Scopes, `eval` and `set` have those of your source where the map tells them; a variable the map says nothing certain about keeps its short name. Conditions, logpoints and the names of functions in the stack are in the short ones. The minifier also removes variables: one that is used once may not be there.

A copy elsewhere on your disk, such as an installed one, needs the folder of the same build:

```bash
bunx sk ctl debug symbols dist/release/.sk/symbols
```

In the inspector, Sources asks for the folder when an app has no map. The debug ID in the folder has to be that of the app; the map of another build is refused. Without a map, all the modules are in the script `sk://app.prod.js`, in the lines of the code the app runs.

## Look around and go on

```bash
bunx sk ctl debug stack                    # the calls, and who waits for them at an `await`
bunx sk ctl debug frame 2                  # work in the third call from now on
bunx sk ctl debug scopes                   # its variables
bunx sk ctl debug props 1.7                # the properties of the object listed as (1.7)
bunx sk ctl debug eval "order.items.length"
bunx sk ctl debug set total 0
bunx sk ctl debug step                     # over, into, out, or `to 24`
bunx sk ctl debug resume
```

A step ends in your code. It passes over what the compiler added, the runtime and packages, and `step into` goes through them to the function of yours they call. From a pause inside a package it steps through that package.

A step over an `await` ends behind it, in the same call, however long it takes. Frame numbers and object numbers belong to one pause: used after it, they give an error and not other data.

`eval` and `set` run code in the paused app with all its effects. `debug stop` ends an evaluation that hangs.

## What stands still

A pause stops the JavaScript of all the app's windows: input, timers, promises, network callbacks and frames wait for the resume. The windows still move and can be closed, and a bar in each says that the app is paused. **Resume** on that bar works without the devtools.

- `ping`, `logs`, `net`, `issues`, `sources` and `perf` answer during a pause, and `eval` runs in the selected frame. Every other command answers at once that the app is paused.
- Closing the window or quitting resumes the app, and nothing stops it on the way out.
- `location.reload()` ends the pause and starts the page again.
- Workers keep running.

## Workers and isolates

A [worker](/guides/workers/) and an [isolate](/guides/isolates/) with a VM of its own (`IsolateLevel.Moderate`) pause by themselves: the window, and every other worker, goes on. A breakpoint is set in each of them that loads the file, also in one that starts later, before its first line runs.

`debug wait` ends with the first pause, wherever that is, and names what paused. Pass that name as `--context` to look around in it and to go on:

```bash
bunx sk ctl debug wait
bunx sk ctl debug scopes --context worker:1
bunx sk ctl debug step --context worker:1
bunx sk ctl debug resume --context worker:1
```

```text
worker:1 (thumbnails): paused (1, breakpoint 1) in scale at src/scale.ts:12:3
    const ratio = width / image.width;
also main: running
```

- Without `--context`, commands other than `wait` are about the window. `debug` lists what else there is.
- `debug break`, `unbreak`, `exceptions`, `enable` and `detach` hold in every context.
- `sk ctl eval --source worker:1` runs in the frame that is selected there.
- `terminate()` ends a paused worker or isolate at once. The `taskTime` of an isolate does not pass while it is paused.
- An isolate with `IsolateLevel.Low` shares the window's thread, so it pauses with the window, as the context `main`.

## Sessions

Breakpoints belong to a session, and the app resumes when the last session ends. `sk ctl` uses one named `ctl`, which ends with `debug detach` or five minutes after the last `debug` command; `eval`, `logs` and the others do not extend it. `--session <name>` keeps two scripts out of each other's way.

End a session when you are done. While the debugger is attached, `await` takes about five times as long, and as soon as something can stop, code runs without the optimizing compiler: a tight loop can take fifty times as long. Without a session the app runs at full speed. Opening the devtools attaches the debugger only if they have breakpoints saved for the app.

## Where it does not work

- On Linux.
- In an app [embedded in your own executable](/embedding/dev-loop/#the-debugger), `sk dev --exe` included, unless that program allows it. It can also refuse a single pause; then the app runs on, and `debug` says so.
- In an app that runs from its [native image](/guides/aot/#debugging): machine code has no places to stop at. Start the app with the environment variable `SK_APP_ENGINE=jit`, and it runs its JavaScript instead. Without a JIT (`"publishJit": false`) use `sk dev`, or publish without that setting.
- In isolates with `IsolateLevel.Max`, which run in a process of their own, and in audio worklets.

There, `debug` says why and what to do instead, and `debugger` statements do nothing.

## For your own client

The [devtools protocol](/devtools/scripting/#follow-updates-over-tcp) has one command, `debug`, whose `op` names the operation. An app that can be debugged lists the feature `debug` in the reply to `ping`.

```json
{ "id": 7, "token": "<token>", "cmd": "debug", "op": "break", "url": "src/cart.ts", "line": 18 }
```

| `op`                                  | Arguments                                                       | `data` of the reply                                            |
| ------------------------------------- | --------------------------------------------------------------- | -------------------------------------------------------------- |
| `status`, `enable`, `detach`, `pause` | `statements: false` with `enable`: ignore `debugger` statements | the state: `paused`, `breakpoints`, `exceptions`               |
| `wait`                                | `timeoutMs`, at most 5000                                       | the state, at the pause or after that time                     |
| `break`                               | `url` or `script`, `line`, `column`, `condition`, `log`         | the breakpoint, with its `places`, or a `note` why it has none |
| `break` at an element                 | `node` or `selector`, `on`, `wait`                              | the breakpoint, with its `node`, `label` and `selector`        |
| `unbreak`, `exceptions`               | `breakpoint`; `mode`                                            | the state                                                      |
| `resume`, `step`                      | `kind`: `over`, `into`, `out`, or `to` with a place             | the state                                                      |
| `stack`, `select`                     | `offset`, `limit`; `frame`                                      | `frames`, `selected`, `awaiting`                               |
| `scopes`, `properties`                | `frame`, `scope`, `limit`; `object`                             | `this` and `scopes`; `properties` and `prototype`              |
| `eval`, `set`                         | `expression`, `frame`; `name`, `scope`                          | `result`, and `threw` if that is what the code threw           |
| `scripts`, `source`                   | `url` or `script`, `line`, `limit`                              | `scripts`; `text` from `line` on                               |
| `symbols`                             | `folder`                                                        | the state                                                      |
| `stop`                                |                                                                 | `stopped`                                                      |

- Lines and columns count from 1. A place with a `file`, an absolute path, is in that source file, and `generated` has the line and column in the code the app runs. Without `file` the place is in that code, and `unmapped` says why if it is the app's. `outdated` marks a file that was edited since.
- `refused` in the state says that the program around an [embedded app](/embedding/dev-loop/#the-debugger) refused the last pause, and where. A `wait` ends with that as its error.
- `"wait": true` with a `selector` that finds nothing sets the breakpoint anyway, with `waits`: it takes the first element the selector finds.
- `domBreakpoints` in the state has the breakpoints at elements. A pause at one has the `reason` `dom`, what is about to change in `dom`, and the name of an attribute in `attribute`.
- `noDebugger` in the reply to `ping` says why an app without the feature `debug` cannot be debugged.
- `"generated": true` with `break`, `source` and `step` makes `line` one of the code the app runs.
- `context` is `main`, `worker:<id>` or `isolate:<id>`; without it a request is about `main`, and `wait` about all of them. `contexts` in the state has their names, a `label`, the pause each is at, and `unavailable`, the reason why one cannot be debugged. A number of a script belongs to its context: a place outside of `main` names it.
- Every pause has a number, counted by each context from 1. Send it as `pause`, and a request that arrives after the app went on is an error.
- A command that hits a breakpoint is answered with `"ok":false`, `"pending":true` and the pause's number in `paused`. Commands the pause refuses have `paused` without `pending`.
- Without `session`, breakpoints last as long as the connection.
- `"sub": ["debug"]` streams `"event":"debug"` with a `type`: a `state` for each context first, then `paused`, `resumed`, `breakpoint` when one changes, `contexts` when one starts or ends, and `finished` with the result a pause held up.
