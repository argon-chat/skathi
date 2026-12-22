---
title: Debugging JavaScript
label: Debugger
description: Stop a running app at a line, step through it, look at its variables and change them, from a terminal, a script or a coding agent with sk ctl debug.
section: Devtools
order: 9
---

`sk ctl debug` stops the app's JavaScript at a line and shows what is there: the call stack, the variables, the exception. It works on a window started with `sk dev`, and on a packaged app that has the devtools. The debugger runs on Windows and macOS.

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

Line numbers are those of **the code the app runs**, after the compiler. For a `.vue` file and for most TypeScript they differ from the file in your editor. `debug source` prints that code with its numbers:

```bash
bunx sk ctl debug source src/cart.ts --limit 30
bunx sk ctl debug source                   # around the selected frame, during a pause
```

A module is named by its path from the folder `sk dev` runs in, or the end of that path. In a packaged app every module is in the script `sk://app.prod.js`. `debug scripts` lists what has loaded. A breakpoint may come before its module: it waits, and it finds its place again after a reload or a hot update.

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

A step over an `await` ends behind it, in the same call, however long it takes. Frame numbers and object numbers belong to one pause: used after it, they give an error and not other data.

`eval` and `set` run code in the paused app with all its effects. `debug stop` ends an evaluation that hangs.

## What stands still

A pause stops the JavaScript of all the app's windows: input, timers, promises, network callbacks and frames wait for the resume. The windows still move and can be closed, and a bar in each says that the app is paused. **Resume** on that bar works without the devtools.

- `ping`, `logs`, `net`, `issues`, `sources` and `perf` answer during a pause, and `eval` runs in the selected frame. Every other command answers at once that the app is paused.
- Closing the window or quitting resumes the app, and nothing stops it on the way out.
- `location.reload()` ends the pause and starts the page again.
- A worker keeps running, and `debug` cannot stop it.

## Sessions

Breakpoints belong to a session, and the app resumes when the last session ends. `sk ctl` uses one named `ctl`, which ends with `debug detach` or five minutes after the last `debug` command; `eval`, `logs` and the others do not extend it. `--session <name>` keeps two scripts out of each other's way.

End a session when you are done. While the debugger is attached, `await` takes about five times as long, and as soon as something can stop, code runs without the optimizing compiler: a tight loop can take fifty times as long. Without a session the app runs at full speed. Opening the devtools does not attach the debugger.

## Where it does not work

- On Linux.
- In an app [embedded in your own executable](/embedding/dev-loop/): a pause would stop the rest of your program.
- In the `aot-nojit-devtools` workload, and in functions of a [native image](/guides/aot/), which run without stopping.
- In workers and isolates.

There, `debug` says why, and `debugger` statements do nothing.

## For your own client

The [devtools protocol](/devtools/scripting/#follow-updates-over-tcp) has one command, `debug`, whose `op` names the operation. An app that can be debugged lists the feature `debug` in the reply to `ping`.

```json
{ "id": 7, "token": "<token>", "cmd": "debug", "op": "break", "url": "src/cart.ts", "line": 18 }
```

| `op`                                  | Arguments                                                       | `data` of the reply                                  |
| ------------------------------------- | --------------------------------------------------------------- | ---------------------------------------------------- |
| `status`, `enable`, `detach`, `pause` | `statements: false` with `enable`: ignore `debugger` statements | the state: `paused`, `breakpoints`, `exceptions`     |
| `wait`                                | `timeoutMs`, at most 5000                                       | the state, at the pause or after that time           |
| `break`                               | `url` or `script`, `line`, `column`, `condition`, `log`         | the breakpoint, with the `places` found so far       |
| `unbreak`, `exceptions`               | `breakpoint`; `mode`                                            | the state                                            |
| `resume`, `step`                      | `kind`: `over`, `into`, `out`, or `to` with a place             | the state                                            |
| `stack`, `select`                     | `offset`, `limit`; `frame`                                      | `frames`, `selected`, `awaiting`                     |
| `scopes`, `properties`                | `frame`, `scope`, `limit`; `object`                             | `this` and `scopes`; `properties` and `prototype`    |
| `eval`, `set`                         | `expression`, `frame`; `name`, `scope`                          | `result`, and `threw` if that is what the code threw |
| `scripts`, `source`                   | `url` or `script`, `line`, `limit`                              | `scripts`; `text` from `line` on                     |
| `stop`                                |                                                                 | `stopped`                                            |

- Lines and columns count from 1.
- Every pause has a number. Send it as `pause`, and a request that arrives after the app went on is an error.
- A command that hits a breakpoint is answered with `"ok":false`, `"pending":true` and the pause's number in `paused`. Commands the pause refuses have `paused` without `pending`.
- Without `session`, breakpoints last as long as the connection.
- `"sub": ["debug"]` streams `"event":"debug"` with a `type`: `state` first, then `paused`, `resumed`, `breakpoint` when one changes, and `finished` with the result a pause held up.
