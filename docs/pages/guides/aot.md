---
title: Ahead-of-time compilation
label: AOT compilation
description: Compile a desktop app for Windows x64, Linux x64 or macOS arm64 with Mini. Learn what to ship, how to check compatibility and how to debug an AOT build without JavaScriptCore.
section: Guides
group: Performance
order: 10
status: experimental
---

`sk publish --aot` compiles a desktop app to machine code for **Windows x64, Linux x64 or macOS arm64**. Every AOT build runs on Mini, a Rust runtime that provides the JavaScript built-ins and garbage collector. The app ships without JavaScriptCore, a JIT or a JavaScript interpreter.

Mini is experimental. Run the packaged app through the interactions your users rely on, including worker and worklet startup. A successful build verifies the image and its interface with the host. It cannot verify every JavaScript operation the app will use.

## Turn it on

Build on the same operating system and CPU architecture as the target. Set up the local toolchain first on [Linux x64](#building-on-linux-x64) or [Apple silicon](#building-on-apple-silicon). Then run these commands in the app directory.

```sh
bunx sk check
bunx sk run --aot
bunx sk publish --aot
```

- `sk run --aot` builds and launches the app. Use `sk build --aot` to make the same debug build without starting it.
- `sk publish --aot` makes a release build in `dist/release`.
- `sk dev` always uses JavaScriptCore, with hot reload.

To enable AOT for every build, set [`aot`](/sk-config/#aot) in the app configuration.

```json title="sk.config.json"
{
  "name": "notes",
  "aot": true
}
```

`--no-aot` overrides the setting for one build. Use it for Linux arm64, Intel Macs and cross-platform builds.

## Mini AOT without JavaScriptCore

|                                          | JavaScriptCore (default)                     | Mini (`--aot`)                                             |
| ---------------------------------------- | -------------------------------------------- | ---------------------------------------------------------- |
| Platforms                                | Windows, macOS, Linux                        | Windows x64, Linux x64 and macOS arm64, native builds only |
| At startup                               | Loads JavaScript or cached bytecode          | Verifies and runs the native image                         |
| Code shipped for the app                 | `app.prod.js`                                | Machine code in the executable or a signed dylib           |
| Workers and audio worklets               | Can load bundled JavaScript                  | One native image per bundled script                        |
| `eval`, `new Function` and WebAssembly   | Available                                    | Unavailable                                                |
| JavaScript breakpoints and console input | Available with the appropriate devtools host | Use `sk dev` or a separate JavaScriptCore build            |

Use a JavaScriptCore build if you need [isolates](/guides/isolates/), [a payload for your own host](/embedding/shipping/#aot-for-your-own-executable), [feature trimming](/guides/best-practices/#leave-out-features-the-app-does-not-use) or the IoT edition. Mini requires a standalone executable. The CLI rejects `--payload-only` and skips trimming when you request `--trim`.

### Upgrading an existing AOT app

- The older `--mini` flag is an alias for `--aot`. Remove `publishJit` from `sk.config.json`. The CLI warns and ignores that setting.
- Remove any overrides that point to a JavaScriptCore AOT workload. Let `sk` choose a matching Mini workload and compiler.
- Remove `SK_APP_ENGINE=jit` and `SK_AOT_MEMORY_PROFILE` from launch scripts. Mini has its own allocator and cannot switch to JavaScriptCore. Build a second executable with `--no-aot` to compare runtimes.
- On Apple silicon, rebuild all images with the matching Mini compiler. For Linux arm64, Intel Macs or an embedded host, use `--no-aot`. An unsupported AOT target stops the build.

## How it works

<div class="pipeline">
<p class="pipeline-phase">During <code>sk build --aot</code> or <code>sk publish --aot</code></p>

1. **Bundle the app.** Skathi compiles Vue or Svelte components and TypeScript into JavaScript. The release build tree-shakes and minifies the bundle.

2. **Check the app.** [`sk check`](#before-the-first-aot-build-sk-check) examines the app and its dependencies. Errors stop the build.

3. **Compile the image.** `sk-aot` compiles the startup scripts and the app together. Bun's frontend produces an intermediate representation. The compiler uses a pinned JavaScriptCore backend to generate machine code on the build machine.

4. **Package the app.** The Mini workload checks the image against its runtime interface and manifest. On Windows and Linux, Mini embeds the main image in the executable and writes each worker and worklet to a separate library by default. [Single-file releases](#what-you-ship) embed those images too. macOS stores each image in a signed library inside the app bundle.

<p class="pipeline-phase" data-tone="run">Each time the user starts the app</p>

5. **Start Mini.** The operating system maps the native code into memory. Mini checks the manifest, startup scripts and image hash before running the native entry. A missing or incompatible image stops startup. There is no JavaScript fallback.

</div>

### Where sk-aot comes from

`sk` selects the workload for the build. Debug builds and releases with `"publishDevtools": true` use `mini`. Other releases use `mini-no-devtools`.

By default `sk` looks for a matching compiler in the source checkout and the local cache. If a matching release provides `sk-aot`, the CLI can download it and verify it against the release manifest. `sk prune` removes compilers for other versions.

For a local toolchain, pass `--workload <exe>` to select a bare Mini workload and `--aot-compiler <exe>` to select the matching compiler. The corresponding environment variables are `SK_MINI_HOST` and `SK_AOT_COMPILER`. Set `SK_HOST_OFFLINE=1` to prevent downloads.

### Building on Linux x64

The Linux port currently requires a local compiler and Mini workload. Use a glibc system with an x86-64-v3 CPU, Bun 1.5 or later, Rust through rustup and the usual Linux host build dependencies. Install Clang 20, `pkg-config` and the development files for ICU 69 or later (`libicu-dev` on Ubuntu). From the root of a Skathi checkout, run

```sh
git submodule update --init
bun install --frozen-lockfile
export CC=clang-20 CXX=clang++-20
bash vendor/redjs/setup.sh --platform linux-amd64
bun tools/sk-aot/setup.ts
(cd tools/sk-aot && cargo build --release --locked --target x86_64-unknown-linux-gnu)
bun packages/cli/cli/sk.ts workload build mini mini-no-devtools
bun packages/cli/cli/sk.ts workload info --variant mini
bun packages/cli/cli/sk.ts run apps/hello --aot
```

Check for `x86_64-linux`, `references=narrow` and `no-jsc` in the host report. The CLI finds the compiler in the checkout. To use it from another project, set `SK_AOT_COMPILER` to the absolute path of `tools/sk-aot/target/x86_64-unknown-linux-gnu/release/sk-aot`.

### Building on Apple silicon

The macOS arm64 port currently requires a local Mini workload and compiler. Published releases do not include them yet. Use arm64 Bun 1.5 or later, Rust through rustup and the Xcode command line tools. From the root of a Skathi checkout, build the compiler and both host variants.

```sh
git submodule update --init
bun install --frozen-lockfile
bash vendor/redjs/setup.sh
bun tools/sk-aot/setup.ts
(cd tools/sk-aot && cargo build --release --locked --target aarch64-apple-darwin)
bun packages/cli/cli/sk.ts workload build mini mini-no-devtools
bun packages/cli/cli/sk.ts workload info --variant mini
```

Check for `aarch64-macos`, `references=narrow` and `no-jsc` in the host report. The compiler for the former JavaScriptCore AOT runtime generated images with wide references.

`no-jsc` describes the runtime that executes your app. Mini ships no JavaScriptCore engine. System features such as WebKit views and macOS Writing Tools can still load Apple's `JavaScriptCore.framework` into the process.

`workload build` caches both hosts and the `libskimage.dylib` template the CLI uses to create signed libraries. The CLI in this checkout also finds the compiler automatically. For example, run `bun packages/cli/cli/sk.ts run apps/hello --aot`.

To select these tools from another project, set the paths in the same shell before changing directories. Use the same CLI version in the app.

```sh
export SK_MINI_HOST="$(bun packages/cli/cli/sk.ts workload path --variant mini)"
export SK_AOT_COMPILER="$PWD/tools/sk-aot/target/aarch64-apple-darwin/release/sk-aot"
cd /path/to/your/app
bunx sk run --aot
```

Unset `SK_MINI_HOST` before publishing so the CLI can choose `mini-no-devtools` from the cache. If you move a host, keep `libskimage.dylib` beside `sk-app`.

### What the build leaves behind

The intermediate files stay in `dist/<debug|release>/.sk/aot/`. Keep them for troubleshooting.

| File              | What it is                              |
| ----------------- | --------------------------------------- |
| `native-input.js` | The JavaScript input to `sk-aot`        |
| `app.ir`          | The intermediate representation         |
| `app.image`       | The native image                        |
| `app.native.json` | The manifest used to validate the image |

### What you ship

**Windows x64 and Linux x64.** Set [`"publishSingleFile": true`](/sk-config/#publishSingleFile) in `sk.config.json` and run `sk publish --aot` to embed every [worker](/guides/workers/#in-an-aot-build) and [audio worklet](/guides/audio-worklets/#how-it-runs) in the executable. Ship the executable from `dist/release`. Mini always embeds the main image, manifest, generated SIMD code and assets.

By default, each bundled worker or worklet has its own library. Ship these files beside the executable and keep them from the same build.

| Platform    | Executable   | Workers              | Audio worklets        |
| ----------- | ------------ | -------------------- | --------------------- |
| Windows x64 | `<name>.exe` | `*.worker.image.dll` | `*.worklet.image.dll` |
| Linux x64   | `<name>`     | `*.worker.image.so`  | `*.worklet.image.so`  |

On Windows, Mini embeds any required ICU data. Each embedded worker or worklet uses up to three PE sections. If the executable runs out of section headers, combine modules or turn off `publishSingleFile`.

On Linux, Mini uses the system ICU, so `"intl": "invariant"` has no effect. The target needs the ICU major version used to build the host. Check the linked libraries with `ldd` on your own build before distributing it.

**macOS arm64.** Ship the entire signed `.app` from `dist/release`. Leave `publishSingleFile` unset. Skathi signs the native libraries before signing the bundle. Keep the files together and do not replace them after signing.

The default ad hoc signature supports local testing. For a hardened release, set `macos.sign` to your Developer ID Application identity so the app and its libraries share a Team ID. Enabling the hardened runtime with ad hoc signatures can prevent macOS from loading the image.

| Bundle path                                 | Contents                                      |
| ------------------------------------------- | --------------------------------------------- |
| `Contents/MacOS/<name>`                     | The Mini host                                 |
| `Contents/Resources/app.skpk`               | Configuration, image manifests and assets     |
| `Contents/Frameworks/app.image.dylib`       | The main image and any generated SIMD kernels |
| `Contents/Frameworks/*.worker.image.dylib`  | One signed library per bundled worker         |
| `Contents/Frameworks/*.worklet.image.dylib` | One signed library per bundled audio worklet  |

All three platforms omit `app.prod.js` from the shipped payload. Keep the [symbols](/guides/crash-reports/) for each release so you can read crash reports from that build.

## Before the first AOT build: sk check

Run `sk check` on the app before you turn AOT on. An AOT build runs the check with Mini’s compatibility rules and stops on errors. The code ranges below cover common diagnostics.

| Codes    | Severity                   | Meaning                                                                                                                                                                     |
| -------- | -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SK1xxx` | Error: the AOT build stops | Breaks under AOT. See [Built-ins are read-only](#built-ins-are-read-only).                                                                                                  |
| `SK2xxx` | Warning or error           | Unsupported [code made at run time](#code-made-at-run-time), worker or worklet URLs, and [tight loops](#tight-loops) that may need attention.                               |
| `SK3xxx` | Warning                    | Typing quality: code the type checker cannot vouch for. See [Typing warnings](#typing-warnings).                                                                            |
| `SK4xxx` | Warning                    | CSS the renderer does not apply, in the app's stylesheets, `<style>` blocks and `style` attributes; one summary per package.                                                |
| `SK5xxx` | Error or warning           | Vue and Svelte features that do not work or work differently. See [Vue support](/guides/vue-support/) and [Svelte support](/guides/svelte-support/).                        |
| `SK6xxx` | Error or warning           | Permissions: a [`dlopen()`](/std/dlopen/) of a library that sk.config.json does not allow, or a dependency that imports `skathi:ffi`. `check.allow` cannot hide the errors. |
| `SK7xxx` | Error                      | Numeric types and [SIMD kernels](/std/simd-kernel-f32/). [SK7002](/sk-check/sk7002/) and [SK7003](/sk-check/sk7003/) stop JIT and AOT builds.                               |

Every code has a page in the [`sk check` reference](/sk-check/). `sk explain <code>` prints the same in the terminal, and `sk explain --list` lists them all. `sk check --deny-warnings` also fails on warnings, for CI.

### Built-ins are read-only

AOT compilation assumes built-ins keep their original definitions. `sk check` enforces this compiler restriction with the SK1 codes. It flags changes to built-in methods and prototypes and replacements of globals such as `Map` or `JSON`. Wrap the operation in your own function.

Some optimizations also rely on a property being absent. For example, adding `Array.prototype.then` would change how promises resolve arrays, so the checker rejects it. A new helper such as `Array.prototype.last` is allowed.

```ts
// SK1001
const push = Array.prototype.push;
Array.prototype.push = function (...items) {
  track(items);
  return push.apply(this, items);
};

// Works with and without AOT
function pushTracked<T>(list: T[], ...items: T[]): number {
  track(items);
  return list.push(...items);
}
```

Only patch methods such as `console.error` in a JavaScriptCore build. [`Runtime.isAot()`](/std/runtime-is-aot/) tells you which runtime is running the app.

```ts
import { Runtime } from "skathi:runtime";

if (!Runtime.isAot()) {
  const original = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    record(args);
    original(...args);
  };
}
```

`sk check` does not report an assignment under `if (!Runtime.isAot())`. It does check a computed key that is one of a few literals, such as `console[level] = …` in a loop over `["error", "warn"]`.

When the entry of a built app throws before it has mounted anything, with or without an image, the host opens its error dialog with the message instead of leaving an empty window. The line is in the log as `[crash] the app's entry threw and mounted nothing`.

When the finding is in a dependency, look for a version or an option that does not patch built-ins. If the code that patches is never reached in your app, `sk.config.json` can silence the code for that package:

```json title="sk.config.json"
{
  "check": {
    "allow": { "SK1001": ["some-package"] }
  }
}
```

`"allow"` maps a code to package names or app-relative globs such as `src/legacy/**`.

Allowing a finding changes the report. It cannot make an unsupported operation work in Mini.

### Code made at run time

Mini runs only code compiled during the build. An AOT build treats SK2001–SK2003 and SK2009–SK2012 as errors. The report points to the original source file, line and column, including calls inside bundled packages.

- **SK2001 and SK2002** flag calls that evaluate source, including calls through constant aliases, `Reflect.apply` and the constructors of async and generator functions. Use precompiled templates and validators, or choose a library mode that avoids generating JavaScript. Reading `eval.name` or passing a number to `eval` does not run source.
- **SK2003** flags a string passed to `setTimeout` or `setInterval`. Skathi timers require functions in every build.
- **SK2004** warns about a computed `import()` or `require()`. The name may resolve to a module already in the image. Use literal imports or `import.meta.glob` to make the set of modules explicit.
- **SK2009** flags WebAssembly. Build with `--no-aot` if your app depends on it.
- **SK2010** flags `location.reload()`. Restart the app to run the image again.
- **SK2011** flags an unbundled worker or worklet and calls to `importScripts` that load source. Use a static `new URL("./file.ts", import.meta.url)` directly in the call. A `?worker` import gives you a constructor, `?worker&url` gives you a worker URL and `?worklet` gives you a worklet URL. Use static imports inside a module worker. An AOT build stops on SK2011 even when `check.allow` lists it.
- **SK2012** flags an external module URL left in the bundle. Include the module in the application and import it locally.

Iterators, generators, `yield*`, `for await`, `async` functions and `try`/`catch`/`finally` work in compiled code. An optimization warning about a loop does not prevent these constructs from running.

The checker cannot predict a function or module selected by input at run time. If `globalThis[name]` selects `Function`, attempting to compile a function throws a `TypeError`. Passing source text to `eval` throws an `EvalError`. A dynamic import of a missing module rejects its promise. None of these operations starts an interpreter.

### Tight loops

For arithmetic on a whole typed array or [`NativeBuffer`](/std/native-buffer/), [`skathi:intrinsics`](/std/simd/) runs the loop in native code with one call from JavaScript. For example, `Simd.addF32(dst, a, b)` adds two ranges element by element. Combine several operations in a [single-precision](/std/simd-kernel-f32/), [double-precision](/std/simd-kernel-f64/) or [signed integer](/std/simd-kernel-i32/) kernel. All three work under the JIT and in workers. For an explicit instruction set, [check its availability](/std/instruction-sets/) first.

For a workload that accepts compiled kernels, Bun and Vite turn a direct `Simd.kernelF32((x, y) => x.sub(y).abs())` into a compact plan before building the image. The build log reports how many kernels it compiled. The host validates each plan and selects native loops for the CPU running the app. A named callback or a build without a known workload can still construct the plan once at runtime.

The workload has 30 seconds to compile the kernel plans. Each output stream is limited to 32 MiB. If the build hits either limit, reduce the number of distinct kernels. For an output limit, also check whether the workload writes excessive diagnostics.

When the host has no built-in loop for an inline expression, `sk build --aot` can generate one. Each AVX2 vector on Windows and Linux x64 holds eight 32-bit elements or four doubles. Each NEON vector on macOS arm64 holds four 32-bit elements or two doubles. The following kernels read pairs of values and write one result per pair.

```ts
import { Simd } from "skathi:intrinsics";

const difference = Simd.kernelF32((x, y) => x.sub(y).abs().div(x.abs().add(y.abs())));
const out = new Float32Array(2);
difference.run(out, Float32Array.of(3, -2), Float32Array.of(1, 2)); // [0.5, 1]

const larger = Simd.kernelI32((x, y) => x.greaterThan(y).select(x, y));
const peaks = Int32Array.of(-7, 10);
larger.run(peaks, peaks, Int32Array.of(-2, 8)); // [-2, 10]
```

In every kernel, `equal`, `greaterThan` and `lessThan` return a mask. Use `mask.select(a, b)` to choose `a` where the comparison is true and `b` elsewhere. Both expressions run for every element. Integer arithmetic wraps at 32 bits and comparisons use the signed result. Float comparisons with NaN are false.

For a fixed coefficient, put a numeric literal in the expression. For one that varies by batch, pass a number to `run()`. The first input buffer sets the batch length. The second and third inputs can each be a number or a buffer of the same byte length.

```ts
import { Simd } from "skathi:intrinsics";

const fixed = Simd.kernelF32((x) => x.mul(2).add(0.5));
const adjust = Simd.kernelF32((x, gain, bias) => x.mul(gain).add(bias));
const samples = Float32Array.of(3, 8);
const dst = new Float32Array(2);
fixed.run(dst, samples); // [6.5, 16.5]
adjust.run(dst, samples, 2, 0.5); // [6.5, 16.5]
adjust.run(dst, samples, 0.5, Float32Array.of(1, -1)); // [2.5, 3]
```

Generated loops broadcast a scalar across the vector lanes. The build embeds literals in the loop. For `adjust`, it can generate separate loops for two scalar inputs, a scalar gain and a buffer of biases, and a buffer of gains and a scalar bias. Changing the value of a scalar reuses the same loop. Passing two buffers for gain and bias uses the built-in multiply-add loop.

Float scalars must be finite in the chosen precision. Integer scalars must be whole numbers from −2147483648 through 2147483647. These rules apply to both literals and numbers passed to `run()`. The checker allows up to 16 distinct constants per kernel, separate from the limit of 64 operations.

To get a single number for the batch, end a kernel with `sum()`, `min()`, `max()` or `dot(rhs)`. Pass just the inputs to `run()`. For example, this kernel sums the squared differences between two signals.

```ts
import { Simd } from "skathi:intrinsics";

const squaredError = Simd.kernelF32((x, y) => {
  const delta = x.sub(y);
  return delta.dot(delta);
});
squaredError.run(Float32Array.of(4, 6), Float32Array.of(1, 2)); // 25
squaredError.run(Float32Array.of(4, 6), 2); // 20
```

Use `Float64Array` or eight bytes per element of native storage when the calculation needs the full precision of JavaScript numbers. For example, converting 16,777,217 to single precision loses the unit that the following calculation measures.

```ts
import { Simd } from "skathi:intrinsics";

const energy = Simd.kernelF64((value, center) => {
  const delta = value.sub(center);
  return delta.dot(delta);
});
energy.run(Float64Array.of(16777217, 16777218), 16777216); // 5
```

Generated loops keep accumulators in vector registers. The portable plan processes small blocks. Both avoid allocating an output array the size of the input. Float sums and dot products use the [same order](/std/simd-reductions/) across instruction sets for each precision. Integer products and sums wrap to signed 32 bits. A reduction counts as one of the 64 operations and must be the callback's result.

The app and its workers share generated loops for identical plans. Windows stores them in the executable's `.skf32` section. Linux stores them in `sk/kernels.image` in the ELF payload. On macOS they live in `__TEXT,__text` of `app.image.dylib`. Set `SK_PERF=1` to see which loops the host selected. A loop with an explicit `fma()` also needs FMA support. The calculation rounds once with `fma()` and twice with `mul().add()`.

In development, under the JIT or when the CPU cannot run the generated loop, the host uses the portable plan with bounded scratch space. Common formulas such as vector length, `x.sum()` and `x.dot(y)` on float buffers have built-in loops. The image can still include code for scalar inputs. For example, `x.dot(y)` gets a loop for a scalar `y`.

Keep kernel definitions pure. Capturing a coefficient from outside the callback fails with [SK7002](/sk-check/sk7002/). Bind a literal with a local `const` or make the coefficient a kernel parameter. If a kernel uses its third parameter, pass all three inputs to `run()` to avoid [SK7003](/sk-check/sk7003/). The host checks dynamic scalar values, buffer lifetimes, lengths and overlap before writing.

With a direct import from `skathi:intrinsics`, `sk build` can replace `Avx2.isSupported` or `Cpu.supports("avx2")` with a constant before it creates the image. For example, a Windows x64 workload that requires AVX2 gets `true`, and an ARM64 workload gets `false`. Optional features, universal macOS builds and workloads without CPU information keep the runtime check. The build log reports how many checks it replaced. To run SIMD instructions, call a buffer operation or kernel explicitly. The build leaves ordinary JavaScript loops alone.

A JIT compiles a loop after watching it run, so it knows which numbers were always integers and which arrays stayed dense. An image is compiled before the app starts and assumes less. In most code that does not show. It shows in a loop whose body is only arithmetic and element access, such as an emulator's or a codec's inner loop, where these warnings point at the shapes that cost the most:

- **SK2005:** a `number` parameter bounds the loop, and the counter is read as a value in the body (`total + i`, `i & 3`). Take an integer copy first, `const end = n | 0`, and compare with that. The copy is only right for a bound that is always an integer from -2^31 to 2^31 - 1. A counter used only as an index is not reported.
- **SK2006:** the loop writes into a `number[]` through a computed index. Keep those numbers in an `Int32Array`, `Uint8Array` or `Float64Array`.
- **SK2007** flags a nested array callback in a tight loop. Measure the same operation with an explicit loop.
- **SK2008:** a `try` statement inside the loop. When an error should stop the loop, put the `try` around it; a loop that has to go on after a failed pass keeps its `try`.

SK2005, SK2006 and SK2007 are reported in TypeScript only. All four look only at a loop (or a callback) with no calls in its body other than `Math`'s; a `catch` block does not count. A loop that runs a few times is not worth changing: list the file under the code in `check.allow`.

These warnings come from benchmarks on the earlier JavaScriptCore AOT runtime. Profile your app on Mini before rewriting a loop.

### Typing warnings

The SK3 warnings measure how much of the code the type checker can vouch for, so that a value at run time is what the code says it is:

- **SK3001, SK3002, SK3004:** dependencies without declarations, `any` in what the app imports, and ambient catch-alls that make imports `any`.
- **SK3003:** `any`, `@ts-ignore` and the catch-alls `Function`, `Object` and `{}` in the app's own code, and variables that are `any` without the word in sight, such as `const data = JSON.parse(text)`.
- **SK3005, SK3006:** assertions the checker takes on trust: `x as unknown as T`, `JSON.parse(text) as Config`, a union narrowed with `as`.
- **SK3007:** non-null assertions `x!` and fields declared with `!`. An element access such as `values[i]!` is not reported.
- **SK3008:** a tsconfig that turns `strict`, or one of its checks, off.

These warnings do not stop the build. The compiler takes the JavaScript bundle as input, after TypeScript types have been removed.

## Debugging

Use `sk dev` for JavaScript breakpoints, console evaluation, heap snapshots and hot reload. `sk run --aot` launches a separate debug build on Mini with the native inspector. You can inspect the tree, styles and logs. To keep the inspector in a private release build, set [`"publishDevtools": true`](/devtools/release-builds/#release-builds).

When an issue appears only in an AOT build, compare `sk run --aot` with `sk run --no-aot`. Check the first error in the host log and run `sk check` again. Use `sk explain <code>` for a diagnostic and its suggested fix.

## Troubleshooting

| Problem                                  | What to do                                                                                                              |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| The target cannot run Mini               | Build natively on Windows x64, Linux x64 or macOS arm64, or pass `--no-aot`.                                            |
| The workload and `sk-aot` disagree       | Use a matching host, compiler and image template from the same SDK version. Check `SK_MINI_HOST` and `SK_AOT_COMPILER`. |
| The compiler fails                       | Inspect `native-input.js` in [the build directory](#what-the-build-leaves-behind).                                      |
| The host rejects the image               | Rebuild with the matching CLI and workload. Keep all [files from that build](#what-you-ship) together.                  |
| The app needs dynamically generated code | Precompile the code, or build the app with `--no-aot`.                                                                  |

## Historical benchmarks

These results describe the revisions listed below. The JavaScriptCore AOT variants are no longer available. For your own measurements, compare two releases built from the same source with `--aot` and `--no-aot`. Save each build in its own directory.

### Where performance stands

The [memory comparison](/comparison/#skathi-runtime-comparison) measures an idle list. This separate test times work on a Vue table with 3,000 rows. Each round creates, updates and reorders rows, recalculates computed values, mounts and removes 500 components repeatedly, then clears the table. The totals exclude the pauses between operations and process startup.

| Vue table, Windows x64 | First round | Second round | Third round |
| ---------------------- | ----------- | ------------ | ----------- |
| JavaScriptCore JIT     | **406 ms**  | **367 ms**   | **333 ms**  |
| JavaScriptCore AOT     | 529 ms      | 493 ms       | 485 ms      |
| Mini AOT               | Failed      | Skipped      | Skipped     |

JavaScriptCore JIT finished each round faster. The largest first-round difference was in computed values, which took 182 ms with JIT and 328 ms with JavaScriptCore AOT. **Mini did not finish the first round.** The app reported an error while toggling the components. No complete timing was available for Mini.

On December 29, 2026, we built three release executables from the same Vue 3.5.41 app with Skathi development revision `d3be1c2b9`. Each completed column shows the median for that round across three fresh processes. The runner stops launching a variant after its first error. [Benchmark revision](https://github.com/argon-chat/skathi/tree/d3be1c2b9/benches/comparison) · [Raw timings](https://github.com/argon-chat/skathi/blob/master/benches/comparison/results/2026-12-29/vue.jsonl)

### macOS arm64 measurements

These measurements cover the former JavaScriptCore AOT runtime and JavaScriptCore JIT. The benchmark predates the macOS port of Mini.

Skathi `86194799` ran on a GitHub-hosted Apple M1 virtual machine (VirtualMac2,1, 7.0 GiB RAM) with macOS 15.8.2. The empty app appends a single `<div>`. Showcase opens its home screen. For each app, JIT and regular AOT used the same release host. Both AOT variants used the compact memory profile. The no-JIT workload omits the JIT and WebAssembly.

Startup is the time from process launch until Skathi starts processing the first frame. The first launch uses a fresh app data directory. Packaging smoke tests had already opened the apps. macOS kept its filesystem cache between launches. The warm startup and memory values are medians of seven new processes per variant, reusing that variant’s app data. Each run rotates which variant starts first. Memory is process RSS and physical footprint, sampled after the first frame marker and again five seconds after it. Showcase continues its home-screen animation during the five seconds without input.

| App      | Engine          | Fresh profile (ms) | Warm (ms) | After first frame, RSS / footprint (MiB) | At 5 s, RSS / footprint (MiB) | Bundle, logical / allocated (MiB) |
| -------- | --------------- | -----------------: | --------: | ---------------------------------------: | ----------------------------: | --------------------------------: |
| Empty    | JIT             |              413.9 |     520.6 |                              77.8 / 26.1 |                   82.2 / 25.8 |                       94.5 / 94.5 |
| Empty    | AOT             |              334.4 |     479.6 |                              77.0 / 26.5 |                   82.1 / 26.6 |                       95.5 / 95.5 |
| Empty    | AOT without JIT |              303.5 |     434.0 |                              76.6 / 26.5 |                   81.7 / 26.5 |                       77.3 / 77.3 |
| Showcase | JIT             |              691.2 |     483.5 |                             115.4 / 70.3 |                  129.5 / 80.0 |                       96.3 / 96.3 |
| Showcase | AOT             |             1145.2 |     358.5 |                             101.5 / 61.4 |                  120.5 / 96.8 |                     100.9 / 100.9 |
| Showcase | AOT without JIT |              895.5 |     291.2 |                             101.1 / 57.9 |                  119.4 / 96.0 |                       82.7 / 82.7 |

Showcase scrolls its main content for 600 animation frames per run. Each column is the median of seven runs. The intervals measure the pacing of animation callbacks. The last column counts intervals over 33.33 ms in a 600-frame run.

| Engine          | Frame p50 (ms) | Frame p95 (ms) | Frames over 33.33 ms |
| --------------- | -------------: | -------------: | -------------------: |
| JIT             |           16.6 |           20.3 |                    0 |
| AOT             |           16.6 |           20.2 |                    0 |
| AOT without JIT |           16.6 |           20.2 |                    0 |

The no-JIT Showcase bundle used 13.6 MiB less disk space than JIT. At five seconds the median RSS fell from 129.5 to 119.4 MiB, while the median physical footprint rose from 80.0 to 96.0 MiB. Across runs the footprint ranged from 79.2 to 110.4 MiB under JIT and from 70.1 to 101.6 MiB under AOT without JIT while Showcase animated. The p95 scroll intervals differed by 0.1 ms on this virtual display.

[Measured SDK revision](https://github.com/argon-chat/skathi/commit/8619479954e87acbe378915815dc1d61b88cee28) · [GitHub Actions run](https://github.com/argon-chat/skathi/actions/runs/44914425380) · [Raw samples and published apps](https://github.com/argon-chat/skathi/actions/runs/44914425380/artifacts/14712114085)
