import type { Severity } from "./schema";

export interface CodeInfo {
  code: string;
  severity: Severity;
  title: string;
  explanation: string;
  example: string;
  fix: string;
  /** The check could not run as asked: exit code 2. */
  fatal?: boolean;
  /** `check.allow` cannot hide it. */
  firm?: boolean;
}

export const RANGES = [
  { from: 0, to: 999, what: "the check itself" },
  { from: 1000, to: 1999, what: "breaks under AOT" },
  { from: 2000, to: 2999, what: "works under AOT, but slower" },
  { from: 3000, to: 3999, what: "typing quality: code the type checker cannot vouch for" },
  { from: 4000, to: 4999, what: "CSS support and rendering compatibility" },
  { from: 5000, to: 5999, what: "Vue and Svelte features that do not work, or work differently, in Skathi" },
  { from: 6000, to: 6999, what: "permissions and modules that reach outside the app" },
  { from: 7000, to: 7999, what: "numeric types and SIMD kernels" },
  { from: 8000, to: 8999, what: 'installable packages: sk.config.json "package"' },
] as const;

const CODES: CodeInfo[] = [
  {
    code: "SK0001",
    severity: "error",
    title: "a file of the bundle cannot be read",
    explanation:
      "The production build put this file into the bundle, but the check could not read it, so nothing in it was checked.",
    example: "a module deleted or locked between the build and the check",
    fix: "Make sure the file exists and is readable, then run sk check again.",
  },
  {
    code: "SK0002",
    severity: "warning",
    title: "a file of the bundle does not parse",
    explanation:
      "The TypeScript parser reports a syntax error in a file the bundler accepted. The file is skipped, so its findings are missing from the report.",
    example: "const x = ;",
    fix: "Fix the syntax error; if the file is valid for the bundler, report it as a bug in sk check.",
  },
  {
    code: "SK0003",
    severity: "error",
    title: "the check configuration is invalid",
    explanation:
      'sk.config.json "check" or the app\'s tsconfig cannot be used as written, for example an unknown code in "check.allow". The check stops with exit code 2 so a typo cannot silently allow everything.',
    example: '"check": { "allow": { "SK9999": ["some-package"] } }',
    fix: 'Use codes from `sk explain --list`; "allow" maps a code to package names or app-relative globs.',
    fatal: true,
  },
  {
    code: "SK0004",
    severity: "error",
    title: "the production build fails, so the bundle's files are unknown",
    explanation:
      "sk check checks exactly the files the production build puts into the bundle. When that build fails, for example on an import that does not resolve, there is no bundle to check.",
    example: 'import { thing } from "a-package-that-is-not-installed";',
    fix: "Fix the build error (sk build shows the same one), then run sk check again.",
    fatal: true,
  },
  {
    code: "SK0005",
    severity: "error",
    title: "an effect shader does not compile",
    explanation:
      "The app's shaders/*.slang are its own `--shading` effects, compiled into the app for every OS by sk build. One of them does not compile, or breaks a rule of the effect schema (an attribute, a parameter type, a name), so sk build refuses the app.",
    example:
      '[SkEffect("ripple")]\nstruct Ripple : IEffect\n{\n    int rings; // parameters are float, float2, float3 or float4\n    float4 shade(EffectInput input) { return float4(0, 0, 0, 0); }\n};',
    fix: "Fix the shader at the reported line; the rules are in the comments of the `sk` prelude (`import sk;`).",
  },
  {
    code: "SK0006",
    severity: "warning",
    title: "the shaders could not be checked",
    explanation:
      "The app has .slang files (CSS effects in shaders/, or window.gpu shaders it imports), but the shader compiler (redslangc) could not be found or downloaded, so they were not compiled, or it compiled a window.gpu shader to WGSL it could not validate. sk build needs it too.",
    example: "SK_HOST_OFFLINE=1 with no cached redslangc",
    fix: "Allow the download once, or set SK_REDSLANGC to a redslangc binary.",
  },
  {
    code: "SK0007",
    severity: "error",
    title: "a window.gpu shader does not compile",
    explanation:
      "A `.slang` file with `[SkShader]` functions is a window.gpu shader: importing it from JS compiles it to WGSL and gives its entry points, structs and bind groups. One of the app's `.slang` files does not compile, mixes an effect with window.gpu entry points, or breaks a rule of `sk.gpu` (Slang's own `[shader]` or `[numthreads]`, the effect prelude imported, a resource outside a `ParameterBlock`, a `bool` in a buffer), so sk build refuses the app.",
    example:
      'import sk.gpu;\n\n[shader("compute")] // [SkShader("compute")] and [SkWorkgroup(64)]\n[numthreads(64, 1, 1)]\nvoid simulate(uint3 id : SV_DispatchThreadID) {}',
    fix: 'Fix the shader at the reported line. Entry points are marked [SkShader("vertex")], [SkShader("fragment")] or [SkShader("compute")] with [SkWorkgroup(x, y, z)]; resources and uniforms are fields of a struct declared as `ParameterBlock<T> name;`; a buffer holds a uint where a bool is meant.',
  },
  {
    code: "SK0008",
    severity: "warning",
    title: "a Vite plugin hook has limited native support",
    explanation:
      "Skathi serves app files from a manifest and uses native hot reload. Browser HTML, preview and HMR hooks do not run. Dev middleware can supply static GET responses.",
    example: "a plugin injects an asset into index.html in transformIndexHtml",
    fix: "Emit files in a build hook or put static assets in public/.",
  },
  {
    code: "SK1001",
    severity: "error",
    title: "a built-in method or property is replaced or deleted",
    explanation:
      "In an AOT image the engine's built-in objects are read-only: replacing or deleting a member they already have throws a TypeError at run time (the build rejects it outright when the assignment is unconditional), even though the property descriptor still reports it as writable. Adding a new member works, except on Object.prototype, Promise.prototype and RegExp.prototype, which take no new members. The methods of `console` are read-only too: a logger that wraps `console.error` throws at its first line. A key that is one of a few literals (`console[level] = …` over a list of names) is checked for each of them, and so are a constant alias (`const AP = Array.prototype`, `const { prototype } = Array`) and a well-known symbol key (`Array.prototype[Symbol.iterator]`). Assignments guarded by a check for the member (polyfills such as `if (!Array.prototype.at) …`), assignments under `if (!Runtime.isAot())` and assignments that put back the value read from the same property are not reported.",
    example: "Array.prototype.push = function (...items) {\n  return items.length;\n};",
    fix: "Leave the built-in alone: call a helper function, or wrap or subclass the object instead of patching it.",
  },
  {
    code: "SK1002",
    severity: "error",
    title: "a built-in is redefined through Object.defineProperty, Object.assign or Reflect",
    explanation:
      "Redefining an existing member of a built-in prototype or constructor through Object.defineProperty, Object.defineProperties, Object.assign, `__defineGetter__` or `__defineSetter__` throws a TypeError in an AOT image, as a plain assignment does. Reflect.set and Reflect.defineProperty do not throw: they return false and leave the built-in unchanged, so code that relies on the patch silently misbehaves.",
    example: 'Object.defineProperty(Array.prototype, "includes", { value: () => false });',
    fix: "Do not redefine built-ins; use a helper function or your own subclass.",
  },
  {
    code: "SK1003",
    severity: "error",
    title: "the prototype of a built-in is changed",
    explanation:
      "Changing what a built-in prototype or constructor inherits from (Object.setPrototypeOf, Reflect.setPrototypeOf or a `__proto__` assignment) throws a TypeError in an AOT image; Reflect.setPrototypeOf returns false instead.",
    example: "Object.setPrototypeOf(Array.prototype, Object.create(null));",
    fix: "Build your own class hierarchy (class MyList extends Array) instead of rewiring the built-in one.",
  },
  {
    code: "SK1004",
    severity: "error",
    title: "a global built-in is replaced or deleted",
    explanation:
      "Replacing or deleting a global the language itself relies on (Array, Map, Object, Math, JSON, Symbol, …) throws a TypeError in an AOT image. Some globals stay replaceable (Promise, Date, Error, console and others the engine marks so); those are not reported.",
    example: "globalThis.Map = class MyMap<K, V> extends Map<K, V> {};",
    fix: "Import your implementation under its own name instead of installing it over the global.",
  },
  {
    code: "SK2001",
    severity: "warning",
    title: "eval runs interpreted",
    explanation:
      "eval still works in an AOT image, but an AOT image has no JIT: the evaluated code runs in the interpreter, and it cannot be optimised with the rest of the program. Direct and indirect eval (`(0, eval)(…)`, `globalThis.eval`) are both reported.",
    example: 'const n = Math.random();\nconst value = eval("1 + " + n);',
    fix: "Replace eval with ordinary code (a lookup table, JSON.parse, a small parser).",
  },
  {
    code: "SK2002",
    severity: "warning",
    title: "the Function constructor runs interpreted",
    explanation:
      "`new Function(…)` and `Function(…)` still work in an AOT image, but the generated function runs in the interpreter, without a JIT. The same holds for the constructor reached another way: `Function.prototype.constructor`, `(() => {}).constructor`, the async and generator forms from `Object.getPrototypeOf(async function () {}).constructor`, and `Reflect.construct(Function, …)`. Libraries that generate their hot code this way (validators, template engines, serialisers) lose most of their speed.",
    example: 'const add = new Function("a", "b", "return a + b");',
    fix: "Write the function in source, or switch the library to its non-generating mode (often called jitless or CSP-safe).",
  },
  {
    code: "SK2003",
    severity: "warning",
    title: "a timer is given a string of code",
    explanation:
      "In a browser, setTimeout, setInterval and setImmediate evaluate a string like eval, which an AOT image could only interpret. Skathi's timers (like Bun's) take functions only: the string never runs, and the timer reports a TypeError when it fires (Bun throws at the call). Code that relies on it is broken on every Skathi host, with or without AOT.",
    example: 'setTimeout("globalThis.ticked = true", 0);',
    fix: "Pass a function: setTimeout(tick, 100).",
  },
  {
    code: "SK2004",
    severity: "warning",
    title: "import() with a computed specifier",
    explanation:
      "The AOT build can only compile modules it can find at build time. With a computed specifier it compiles every file the expression might name and warns; at run time a path it did not compile fails to load.",
    example: 'const name = "home";\nconst page = await import("./pages/" + name + ".ts");',
    fix: 'Use string literals, for example a map of `() => import("./pages/home.ts")` loaders, or import.meta.glob.',
  },
  {
    code: "SK2005",
    severity: "warning",
    title: "a tight loop is bounded by a number that may not be an integer",
    explanation:
      "A JIT watches a loop run, sees that its bound is always a small integer and compiles the counter as an integer. An AOT image is compiled before the app runs and has nothing to watch: a parameter declared `number` may hold a fraction, so the counter compared with it may not stay an integer, and arithmetic on it takes the slower path. In the measured loop, `total = (total + i) | 0` up to a `number` parameter, the image took 0.64 ns per pass against 0.21 under the JIT, and 0.19 with an integer copy of the bound. A counter used only as an index (`values[i]`, `values[i + 1]`) ran as fast either way, so it is not reported. Reported for a `number` parameter that bounds a loop with no calls in its body, when the counter is read as a value in the body, in TypeScript only.",
    example:
      "function checksum(n: number): number {\n  let total = 0;\n  for (let i = 0; i < n; i++) total = (total + i) | 0;\n  return total;\n}\nchecksum(1000);",
    fix: "When the bound is always an integer from -2^31 to 2^31 - 1, take an integer copy before the loop and compare with that: `const end = n | 0; for (let i = 0; i < end; i++)`. A loop that runs a few times is not worth changing: allow the finding in check.allow.",
  },
  {
    code: "SK2006",
    severity: "warning",
    title: "a tight loop writes into a number[] by index",
    explanation:
      "An array can change the kind of values it holds, grow, and have holes, and each indexed store has to allow for that. A JIT learns from the run that a `number[]` stays dense and numeric and drops the checks; an AOT image keeps them. In the measured loop, an interpreter's registers read and written by index, the image was about 2.3 times slower with a `number[]` than with an Int32Array, and the JIT was not. Reported for a store through a computed index into a value typed `number[]`, inside a loop with no calls in its body, in TypeScript only.",
    example:
      "function scale(out: number[], by: number): void {\n  for (let i = 0; i < out.length; i++) out[i] = (i * by) | 0;\n}",
    fix: "Keep numbers a hot loop writes in a typed array of a fixed length: Int32Array, Uint8Array, Float64Array. A loop that runs a few times is not worth changing: allow the finding in check.allow.",
  },
  {
    code: "SK2007",
    severity: "warning",
    title: "an array method with a small callback runs over and over",
    explanation:
      "`forEach`, `map`, `filter`, `reduce`, `some`, `find` and the other array methods that take a callback are built-ins written in JavaScript inside the engine. The app's image does not hold them, so in a process that runs an image they run in the interpreter and call the callback from there, once per element. Over 1,024 numbers, `forEach` with a sum took 9.9 ns per element in the image against 0.49 under the JIT, `reduce` 11.1 against 0.42, `filter` 16.2 against 2.3, `items.map((x) => x.id)` 12.5 against 1.4, and a Map's `forEach` 47 against 5.5; `every`, `find`, `findLast`, `reduceRight`, `flatMap` and a Set's `forEach` were 6 to 30 times slower than under the JIT as well. Written as loops, the sum, the filter, the map and the Map's iteration ran at 0.19, 1.1, 0.9 and 0.7 ns in the image. Reported in TypeScript for such a call on an array (and `forEach` on a Map or Set) whose callback is written in place and would make a tight loop body (no calls but `Math`'s), when the call itself runs once per pass of a loop or per element of an outer array method. A callback that does real work, and a single pass over an array, are not reported: the cost per element adds up when the method runs over and over and the callback costs little.",
    example:
      "function total(rows: number[][]): number {\n  let sum = 0;\n  for (const row of rows) sum += row.reduce((a, b) => a + b, 0);\n  return sum;\n}\ntotal([[1, 2], [3]]);",
    fix: "Where it is hot, write the iteration as a loop: `for (let i = 0; i < values.length; i++)` or `for (const v of values)`. For a short array or code that runs rarely the method is fine: allow the finding in check.allow.",
  },
  {
    code: "SK2008",
    severity: "warning",
    title: "a `try` statement inside a tight loop",
    explanation:
      "Entering a `try` block on every pass costs an AOT image more than it costs the JIT. In the measured loop, a sum over a `number[]` with the addition inside `try`, the image took 0.51 ns per pass against 0.25 under the JIT, and 0.18 with the `try` around the loop. Reported for a `try` in a loop with no calls in its body other than `Math`'s (a `catch` block may call anything), unless the `try` holds a loop itself.",
    example:
      "function sum(values: number[]): number {\n  let total = 0;\n  for (let i = 0; i < values.length; i++) {\n    try {\n      total = (total + values[i]!) | 0;\n    } catch {\n      total = 0;\n    }\n  }\n  return total;\n}\nsum([1, 2, 3]);",
    fix: "When an error should stop the loop, put the `try` around the loop, or check the input before the loop so that nothing in it throws. A loop that has to go on after a failed pass keeps its `try`: allow the finding in check.allow.",
  },
  {
    code: "SK2009",
    severity: "warning",
    title: "WebAssembly runs in its interpreter in an AOT build",
    explanation:
      "A process that runs an AOT image has no JIT, for WebAssembly either: a module made with `WebAssembly.compile`, `instantiate`, their streaming forms or `new WebAssembly.Module` runs in the WebAssembly interpreter. A WebAssembly loop that sums integers took 12.9 ns per pass in a process running an image against 0.23 under the JIT; the same loop in JavaScript, compiled into the image, took 0.19. The `aot-nojit` workload has no WebAssembly at all, and `sk publish` refuses an app whose image names it.",
    example:
      "const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);\nconst module = new WebAssembly.Module(bytes);",
    fix: "When the app's hot path is WebAssembly, build it without AOT (`--no-aot`), or move the work into a native module written in Rust.",
  },
  {
    code: "SK2010",
    severity: "warning",
    title: "`location.reload()` in an AOT build runs the app interpreted",
    explanation:
      "An image's entry runs once per process. After `location.reload()` the host runs the app again from `app.prod.js`, and since the process has no JIT, all of the app's code runs in the interpreter until the app is restarted; in the emulator loop the AOT guide measures, the interpreter was 30 times slower than the image. A host built without the interpreter does not reload at all.",
    example: 'document.addEventListener("keydown", (event) => {\n  if (event.key === "F5") location.reload();\n});',
    fix: "Reset the app's state in place (unmount and mount the root component again, clear stores) instead of reloading, or ask the user to restart the app.",
  },
  {
    code: "SK2011",
    severity: "warning",
    title: "a worker or worklet the build cannot see runs interpreted in an AOT build",
    explanation:
      'An AOT build compiles every worker and audio worklet module it bundles into an image of its own: the scripts named by `new URL("./w.ts", import.meta.url)` in `new Worker()` or `audioWorklet.addModule()`, and `?worker` and `?worklet` imports. A script named by a URL the build cannot read, such as a string or a file in `public/`, is not bundled or compiled: in a process that runs images it runs in the interpreter, without a JIT. A filter or a meter keeps up; heavy work may not.',
    example: 'const context = new AudioContext();\nawait context.audioWorklet.addModule("/crush.worklet.js");',
    fix: 'Name the script where the build can see it: `new URL("./crush.worklet.ts", import.meta.url)`, or a `?worklet` (`?worker`) import. A processor written in Rust and created with `loadNativeAudioWorklet` runs in the audio callback.',
  },
  {
    code: "SK3001",
    severity: "warning",
    title: "a dependency ships no type declarations",
    explanation:
      "This package has no `types`/`typings` entry, no .d.ts beside its modules and no @types package installed, so everything the app imports from it is `any`: the type checker cannot vouch that what the app passes in or gets back is what the code says it is.",
    example: "a JavaScript-only package such as an older jQuery plugin",
    fix: "Install its @types package, prefer a typed alternative, or add a .d.ts for the parts you use.",
  },
  {
    code: "SK3002",
    severity: "warning",
    title: "a dependency's declarations use `any` in what the app imports",
    explanation:
      "The declarations of what the app imports from this package type parameters, results or members as `any` (or as the catch-alls `Function`, `Object`, `{}` and `[key: string]: any`). The type checker cannot vouch for values that cross these declarations: the app's code may treat them as anything. One diagnostic per package, from 15% of the declarations the app reaches (the typing summary lists every package); the worst are listed as related locations. `any` in type-level machinery (constraints, conditional checks, `keyof`, results of callbacks the app passes in, the plumbing of vue-tsc component declarations) is not counted.",
    example: "export declare function parse(input: any): any;",
    fix: "Upgrade to a better-typed version or alternative, or wrap the import in a typed module of your own.",
  },
  {
    code: "SK3003",
    severity: "warning",
    title: "the app's code uses `any` or suppresses type checking",
    explanation:
      "Explicit `any` (annotations, `as any`, `<any>`), parameters that are implicitly `any`, variables inferred as `any` (`const data = JSON.parse(text)`, a `catch` binding when `useUnknownInCatchVariables` is off), the catch-alls `Function`, `Object` and `{}` as the type of a value, and `// @ts-nocheck`, `@ts-ignore` or `@ts-expect-error` turn the type checker off for the code involved: a value there can be anything at run time. One diagnostic per file; the places are listed as related locations.",
    example: "export function total(items: any) { return items.reduce((n, i) => n + i.price, 0); }",
    fix: "Give the values real types; `unknown` plus narrowing where the type is genuinely open.",
  },
  {
    code: "SK3004",
    severity: "warning",
    title: "an ambient catch-all or untyped JavaScript makes imports `any`",
    explanation:
      'A shorthand ambient module (`declare module "x";`), a `declare module "*"`, a package whose "exports" lead TypeScript to its JavaScript instead of the declarations it ships, or an app JavaScript file without JSDoc types gives everything imported through it the type `any`.',
    example: 'declare module "some-package";',
    fix: "Remove the shorthand declaration (or give it a body with real types), and convert the JavaScript file to TypeScript or annotate it with JSDoc.",
  },
  {
    code: "SK3005",
    severity: "warning",
    title: "a double assertion: `as unknown as T`",
    explanation:
      "`x as unknown as T`, `x as any as T` and `<T>(<unknown>x)` make the type checker take `x` as a `T` whatever it was, so it checks nothing about the value; if it is not a `T` at run time, the error shows where it is used, not here. One diagnostic per file; the places are listed as related locations.",
    example:
      'interface User {\n  id: number;\n  name: string;\n}\nconst row: string[] = ["7", "Ada"];\nconst user = row as unknown as User;',
    fix: "Build the `T` from the value (parse it, copy and check its fields), or fix the types so that one plain assertion, or none, is enough.",
  },
  {
    code: "SK3006",
    severity: "warning",
    title: "a type assertion the checker cannot verify",
    explanation:
      "`expr as T` where `expr` is `any` or `unknown` (`JSON.parse(text) as Config`, `(await res.json()) as User`), or where its type is not assignable to `T` (a downcast, a union narrowed by assertion), states something the type checker takes on trust. If the value is not a `T` at run time, the error shows where it is used. `as const`, an assertion to a type the value already has and `as unknown` are not reported. One diagnostic per file; the places are listed as related locations.",
    example: "interface Config {\n  port: number;\n}\nconst config = JSON.parse('{\"port\": 8080}') as Config;",
    fix: "Check the value where it enters the program (`typeof`, `in`, `instanceof`, a type guard or a schema validator) and let the checker narrow it.",
  },
  {
    code: "SK3007",
    severity: "warning",
    title: "a non-null or definite-assignment assertion",
    explanation:
      "`x!` tells the type checker that `x` is neither null nor undefined, and `let x!: T` or a class field `x!: T` that it is assigned before it is read. The checker takes both on trust; when they are wrong, the code reads undefined at run time. `a[i]!` on an element access is not reported: with `noUncheckedIndexedAccess` it is the usual way to read an array whose bounds the code has checked. One diagnostic per file; the places are listed as related locations.",
    example: 'const counts = new Map<string, number>();\nconst total = counts.get("a")! + 1;',
    fix: "Handle the missing value (`if (x === undefined) return;`, `??`, `?.`), and initialise fields in the constructor.",
  },
  {
    code: "SK3008",
    severity: "warning",
    title: "the app's tsconfig turns strict checks off",
    explanation:
      "With `strict` off, or `noImplicitAny`, `strictNullChecks` or `useUnknownInCatchVariables` set to false, the type checker lets implicit `any`, null and undefined, and caught errors of any type through without a word, and the other SK3 codes see less of what it lets through. Reported on the app's tsconfig, naming each of these options that is off, whether set to false or left off by `strict`.",
    example: '{\n  "compilerOptions": {\n    "strict": false\n  }\n}',
    fix: 'Set "strict": true, remove the options that turn its checks off, and fix what the checker then reports.',
  },
  {
    code: "SK4001",
    severity: "warning",
    title: "a CSS property Skathi does not support",
    explanation:
      "The native renderer does not implement this property. This includes declarations whose value comes from var(). Inactive @supports branches, CSS-wide keywords and inert defaults such as float: none are skipped.",
    example: ".card {\n  float: left;\n}",
    fix: "Use what the help line suggests (flex or grid instead of `float`), or remove the declaration. Keep it for a browser build inside `@supports (float: left) { … }`.",
  },
  {
    code: "SK4002",
    severity: "warning",
    title: "a CSS value Skathi does not apply",
    explanation:
      "The property is supported, but not with this value or function: for example the colour functions of `filter`, 3D functions of `transform`, or `width: fit-content`. The declaration is dropped and the app prints an advisory for it while it runs.",
    example: ".avatar {\n  filter: grayscale(1);\n}",
    fix: "Use a value the help line names, or remove the declaration. Keep it for a browser build inside `@supports`.",
  },
  {
    code: "SK4003",
    severity: "warning",
    title: "a CSS selector that never matches in Skathi",
    explanation:
      "The selector uses a pseudo-class or pseudo-element the engine cannot answer (`:lang()`, `::first-line` or `::-webkit-scrollbar`), so the whole rule is dropped.",
    example: "input:lang(fr) {\n  opacity: 0.6;\n}",
    fix: "Select on a class or data attribute the app sets from script, or use the property the help line names.",
  },
  {
    code: "SK4004",
    severity: "warning",
    title: "a CSS at-rule Skathi does not support",
    explanation:
      "The native stylesheet collector ignores this at-rule or query. Check the syntax and initial value of a registered custom property. The diagnostic identifies the relevant rule.",
    example: "@scope (.card) {\n  img { border-radius: 4px; }\n}",
    fix: "Move the rules out of the block, or write the query with what the help line names.",
  },
  {
    code: "SK4005",
    severity: "warning",
    title: "CSS compatibility warnings in a dependency",
    explanation:
      "Stylesheets imported from the package have CSS support or compatibility warnings. Their source locations appear together in this diagnostic.",
    example: 'import "some-ui-kit/dist/style.css";',
    fix: "Check that the package's components the app uses look right; allow SK4005 for the package once they do.",
  },
  {
    code: "SK4006",
    severity: "warning",
    title: "CSS rendering depends on the surrounding layout or paint",
    explanation:
      "The native renderer can draw this pattern differently depending on the computed background, the SVG paint or the display of the parent and siblings. The warning describes the condition. Check the matched element to see whether it applies.",
    example: ".caption { filter: drop-shadow(0 1px 2px black); }",
    fix: "Use the alternative in the help line if the computed style meets the condition.",
  },
  {
    code: "SK4008",
    severity: "warning",
    title: "prefixed font-smoothing",
    explanation:
      "Skathi reads `-webkit-font-smoothing` as `font-smoothing`, the property it documents. Browsers know only the prefixed spelling and apply it only on macOS.",
    example: "html { -webkit-font-smoothing: antialiased; }",
    fix: "Write `font-smoothing` with the same value. Keep the prefixed line beside it only if the same stylesheet also targets browsers.",
  },
  {
    code: "SK4009",
    severity: "warning",
    title: "color above SDR white that is clipped",
    explanation:
      "On a window that draws HDR, a color that computes to `color(srgb …)` or `color(srgb-linear …)` keeps light above SDR white, up to 16 times it and up to the element's `dynamic-range-limit`; a `color-mix()` in `srgb-linear` does too. Every other form of a color, including `color()` in another space, a mix in another space and a relative color in another form, is clipped at SDR white. So is inline SVG, which is rasterized in 8 bits unless every shape in it is painted with `currentColor`.",
    example: ".glow { color: color(display-p3 2 2 2); }",
    fix: "Write the color as `color(srgb-linear r g b)` in multiples of SDR white, at most 16, and mix it `in srgb-linear`. On inline SVG, paint the shapes with `currentColor` and set `color` on the SVG instead.",
  },
  {
    code: "SK5001",
    severity: "error",
    title: "Vue Vapor mode",
    explanation:
      "Skathi renders Vue through runtime-core's virtual-DOM renderer and has no Vapor runtime. With Vue 3.5 the `vapor` attribute is ignored and the component is compiled as a regular one; with Vue 3.6 the compiled component imports Vapor's runtime, which Skathi's `vue` does not export, and the build fails. `createVaporApp`, `defineVaporComponent` and `vaporInteropPlugin` fail the build in either version.",
    example: '<script setup vapor lang="ts">\nconst count = ref(0);\n</script>',
    fix: "Drop `vapor` from the `<script>` tag and mount with `createApp()`: the same component runs on the virtual-DOM renderer.",
  },
  {
    code: "SK5002",
    severity: "error",
    title: "custom elements (web components)",
    explanation:
      "Skathi has no custom elements and no shadow DOM: `customElements.get()` answers undefined and `customElements.define()` throws NotSupportedError. Vue's `defineCustomElement()` returns a class that throws NotSupportedError when constructed, and `useHost()`/`useShadowRoot()` answer null. A Svelte component with `<svelte:options customElement>` compiles to a `customElements.define()` call, which throws when the module loads; `$host()` only compiles in such a component.",
    example:
      'import { defineCustomElement } from "vue";\nimport Counter from "./Counter.vue";\n\ncustomElements.define("my-counter", defineCustomElement(Counter));',
    fix: "Use the component directly (`<Counter />`), and pass what a host element would carry as props or with provide/inject (Vue) or context (Svelte).",
  },
  {
    code: "SK5003",
    severity: "error",
    title: "HTML strings: `v-html`, `innerHTML`, `{@html}`",
    explanation:
      "Skathi's DOM has no HTML parser. `v-html` and a bound `innerHTML` set an attribute instead of building elements, and Svelte's `{@html}` inserts nothing, so the element stays empty.",
    example: '<div v-html="article.body"></div>',
    fix: "Render the content as elements: a component per block, `h()` calls built from parsed data, or text with `{{ }}` / `{expression}` when it is plain text.",
  },
  {
    code: "SK5004",
    severity: "error",
    title: "CSS modules: `<style module>`, `useCssModule()`",
    explanation:
      "The builders do not compile `<style module>`: its rules are added unscoped, under their own class names, and `$style` is undefined, so a template that reads `$style.x` throws while rendering and the component renders nothing. `useCssModule()` answers `{}`.",
    example:
      '<template>\n  <p :class="$style.red">alert</p>\n</template>\n\n<style module>\n.red { color: red; }\n</style>',
    fix: 'Use `<style scoped>` and plain class names (`class="red"`); `v-bind()` in the styles covers values that come from script.',
  },
  {
    code: "SK5008",
    severity: "warning",
    title: "vue-router web and hash history",
    explanation:
      "A Skathi window has one document and no address bar: `history.pushState()` keeps the state but not the URL, and `history.back()`, `forward()` and `go()` do nothing. With `createWebHistory()` or `createWebHashHistory()`, `router.push()` works but `router.back()` and `router.go()` do not, and the app always starts at `/`.",
    example: "const router = createRouter({ history: createWebHistory(), routes });",
    fix: "Use `createMemoryHistory()`: it keeps its own stack, so back and forward work.",
  },
  {
    code: "SK5009",
    severity: "warning",
    title: "server-side rendering and hydration APIs",
    explanation:
      "There is no server-rendered markup in a Skathi window. Vue's `createSSRApp()` behaves as `createApp()`, and `hydrate()` (Vue's or Svelte's) renders the component from scratch, as `render()`/`mount()` do.",
    example: 'createSSRApp(App).mount("#app");',
    fix: "Call `createApp()` (Vue) or `mount()` from `@skathi-native/runtime/svelte` (Svelte).",
  },
  {
    code: "SK5010",
    severity: "warning",
    title: "`v-model.lazy`",
    explanation:
      "`.lazy` syncs on `change`, which text fields do not fire in Skathi. The model updates on every keystroke instead, as plain `v-model` does.",
    example: '<input v-model.lazy="name" />',
    fix: "Drop `.lazy`, or keep a draft value and commit it on `blur` or Enter (`@keydown.enter`).",
  },
  {
    code: "SK5011",
    severity: "warning",
    title: "`<style lang>` preprocessors",
    explanation:
      'The builders do not run Sass, Less or Stylus: a `<style lang="scss">` block is compiled as plain CSS, so variables, mixins and functions reach the engine as written and the declarations that use them are dropped.',
    example: '<style lang="scss">\n$accent: #0af;\n.title { color: $accent; }\n</style>',
    fix: "Write the block as plain CSS (custom properties and nesting cover most of what variables and nesting did), or compile the preprocessor's output to a .css file and import that.",
  },
  {
    code: "SK5012",
    severity: "warning",
    title: "JSX and TSX files in development",
    explanation:
      'sk build and sk publish compile .tsx and .jsx files (with `/** @jsxImportSource vue */` or `"jsxImportSource": "vue"`), but the development builder does not load the app\'s own .tsx and .jsx files, so importing one fails under sk dev.',
    example: 'import Panel from "./Panel.tsx";',
    fix: "Write the component as an SFC, or with `h()` in a .ts file.",
  },
  {
    code: "SK5013",
    severity: "warning",
    title: "a dependency uses Vue or Svelte features Skathi does not support",
    explanation:
      "Components or modules the app imports from this package use what the other SK5 codes report. One diagnostic per package; the places are listed as related locations. The app may not reach them in the parts of the package it uses.",
    example: "a UI kit that renders markdown with `v-html`",
    fix: "Check that the parts of the package the app uses work; allow SK5013 for the package when they do.",
  },
  {
    code: "SK5015",
    title: "feature unavailable in Svelte's native renderer",
    severity: "error",
    explanation:
      "Svelte's experimental custom renderer rejects markup that depends on the DOM renderer, including bindings on elements, transitions and global elements.",
    example: "<input bind:value={name} />",
    fix: 'Set svelte.renderer to "dom", or implement the interaction with event attributes and application state.',
  },
  {
    code: "SK5016",
    title: "Svelte version lacks custom renderers",
    severity: "error",
    explanation:
      "The native renderer uses the experimental API introduced in Svelte 5.59.0. The compiler and runtime come from the app's Svelte installation.",
    example: 'An app with svelte 5.57 and svelte.renderer set to "native".',
    fix: 'Install svelte@^5.59.0, or set svelte.renderer to "dom".',
  },
  {
    code: "SK6001",
    severity: "error",
    title:
      "`skathi:ffi`, `skathi:process`, `skathi:serial`, `skathi:hid`, `skathi:usb` or a socket class of `skathi:network` is imported, but the app allows nothing for it",
    explanation:
      'A library is loaded by a name from "permissions.ffi" in sk.config.json, a program is started by a name from "permissions.process", a serial port is opened when "permissions.serial" names it, a HID device when "permissions.hid" does, a USB device when "permissions.usb" does, and a TCP connection when a rule of "permissions.network.tcp" covers its host and port. The list for the imported module is missing or empty, so every `dlopen()` or `Process.spawn()` in this file throws NotAllowedError, and every `serial.open()`, `hid.open()`, `usb.open()` or `TcpSocket.connect()` rejects with EFORBIDDEN. Importing only `network`, the connection status, from `skathi:network` needs nothing and is not reported. `check.allow` cannot hide this error.',
    example:
      'import { dlopen } from "skathi:ffi";\n\nconst user32 = dlopen("user32", { GetSystemMetrics: { args: ["i32"], returns: "i32" } });',
    fix: 'List what the app loads, starts or opens: "permissions": { "ffi": [{ "name": "user32", "path": "$SYSTEM/user32" }] }, "permissions": { "process": [{ "name": "ffmpeg", "path": "$APP/bin/ffmpeg", "args": true }] }, or "permissions": { "serial": ["/dev/serial/by-id/usb-FTDI_*", { "windows": "COM3" }] }, "permissions": { "hid": [{ "vendorId": "1209", "productId": "0001" }] }, "permissions": { "usb": [{ "vendorId": "1209", "productId": "0001" }] }, or "permissions": { "network": { "tcp": ["192.168.1.50:502"] } }.',
    firm: true,
  },
  {
    code: "SK6002",
    severity: "error",
    title: "`dlopen()` or `Process.spawn()` names something the app does not allow",
    explanation:
      'The name given to `dlopen()`, `Process.spawn()` or `Process.exec()` is not a path: it must be the "name" of an entry in "permissions.ffi" or "permissions.process" of sk.config.json. This one is not there, so the call throws NotAllowedError. An absolute path given to `Process.spawn()` is not checked here: the host compares it with the list when the app runs. `check.allow` cannot hide this error.',
    example:
      '// sk.config.json lists "sqlite3" only\nconst curl = dlopen("curl", { curl_version: { returns: "cstring" } });',
    fix: 'Add an entry for the name ({ "name": "curl", "path": "$APP/lib/curl" }), or use a name that is listed.',
    firm: true,
  },
  {
    code: "SK6003",
    severity: "warning",
    title: "the name given to `dlopen()` or `Process.spawn()` is not a literal",
    explanation:
      'The check compares the name with "permissions.ffi" or "permissions.process". A name computed at run time cannot be compared, so a name that is not in the list shows up only as a NotAllowedError while the app runs. A constant, or a value whose type is a union of string literals, is checked.',
    example: 'const library = dlopen(settings.codec, { decode: { args: ["buffer", "usize"], returns: "i32" } });',
    fix: 'Pass the name as a string literal, or type it as a union of the listed names ("codec" | "codec-fast").',
  },
  {
    code: "SK6004",
    severity: "warning",
    title: 'a "permissions.process" entry finds its program on PATH or takes any arguments',
    explanation:
      'An entry with "$PATH/<name>" starts whichever program of that name comes first on PATH when the app runs, so whoever can change PATH or write to a folder on it chooses the program. An entry with "args": true lets the app\'s code pass any arguments, so a program meant for one job can be made to do another (`git -c core.sshCommand=…` runs a command of its own). The warning is reported where `skathi:process` is imported.',
    example: '"permissions": { "process": [{ "name": "git", "path": "$PATH/git", "args": true }] }',
    fix: 'Ship the program in the app ("$APP/bin/tool") or give its absolute path, and list the arguments it may take: "args": ["status", { "pattern": "--porcelain(=v[12])?" }]. Allow SK6004 once the entry is what you mean.',
  },
  {
    code: "SK6005",
    severity: "warning",
    title:
      "a dependency imports `skathi:ffi`, `skathi:process`, `skathi:fs`, `skathi:sqlite`, `skathi:serial`, `skathi:hid`, `skathi:usb` or a socket class of `skathi:network`",
    explanation:
      "Code in node_modules loads native libraries and calls them inside the app's process, starts programs, reads and writes files, opens serial ports, HID or USB devices, or connects to hosts on the network, with the permissions the app's sk.config.json gives. It can use any entry in the list, not only the one the package is for, and with `skathi:fs` the app's own folders too.",
    example: 'node_modules/some-codec/index.js: import { dlopen } from "skathi:ffi";',
    fix: "Read what the package loads, calls, starts, touches on disk, sends to a port or device, or connects to; allow SK6005 for the package once you trust it.",
  },
  {
    code: "SK6008",
    severity: "warning",
    title: 'an absolute path given to `fs.*` is not covered by "permissions.fs"',
    explanation:
      'The path is a literal, and no literal entry of "permissions.fs" for the same platform covers it (for a write, an entry under "write"). Unless an entry starting with $HOME, $DOCUMENTS, $DOWNLOADS or $DESKTOP does, which the check cannot expand on this machine, the call rejects with EFORBIDDEN. The app\'s own folders need no entry, but their paths come from `dirs`, not literals.',
    example: 'await fs.readText("/etc/panel/config.toml"); // "permissions.fs" lists "/var/lib/panel" only',
    fix: 'Add the path or a folder above it to "permissions.fs" ("read" or "write"), or keep the file in the app\'s own folders: Path.join(dirs.config, "config.toml").',
  },
  {
    code: "SK6009",
    severity: "warning",
    title: 'a "permissions.fs" entry opens the whole home folder or a whole disk',
    explanation:
      'An entry of "$HOME", a drive root (C:\\) or "/" lets the app\'s code, and every package in it, read or write everything the user can. The host still keeps its own folders closed, but the user\'s documents, keys and other apps\' data are open. The warning is reported where `skathi:fs` or `skathi:sqlite` is imported.',
    example: '"permissions": { "fs": { "read": ["$HOME"] } }',
    fix: 'List the folders the app needs: "$DOCUMENTS/Reports", "$DOWNLOADS". Allow SK6009 once the wide entry is what you mean.',
  },
  {
    code: "SK6010",
    severity: "warning",
    title: '"permissions.serial" allows any serial port',
    explanation:
      'With "*", "/dev/*" or "COM*" the app\'s code, and every package in it, can open every serial port on the machine: a modem, a console cable, another device\'s programming port. Terminals and other devices that are not serial ports stay closed. The warning is reported where `skathi:serial` is imported.',
    example: '"permissions": { "serial": ["*"] }',
    fix: 'Name the ports the app uses: "/dev/serial/by-id/usb-FTDI_FT232R_A50285BI-if00-port0", "/dev/ttyUSB*", { "windows": "COM3" }. Allow SK6010 once any port is what you mean, as in a terminal app that lets the user pick any port.',
  },
  {
    code: "SK6011",
    severity: "warning",
    title:
      'a "permissions.serial" USB rule names only a vendor, or a "permissions.hid" or "permissions.usb" rule names no product',
    explanation:
      'A rule with "vendorId" and no "productId" allows every serial port, HID device or USB device that vendor makes: FTDI, Silicon Labs, WCH and Microchip chips sit in thousands of products, from debug probes to 3D printers and UPS units. Some vendor ids are shared by many makers: 1209 (pid.codes), 16c0 (V-USB and Teensy), 0483 (STMicroelectronics) and 303a (Espressif) are in boards of every kind. A HID rule without "productId" is reported whatever else it names: "interface" and "usagePage" narrow which part of a device opens, not which devices; the same holds for "interfaces" in a USB rule. The warning is reported where `skathi:serial`, `skathi:hid` or `skathi:usb` is imported.',
    example: '"permissions": { "serial": [{ "usb": { "vendorId": "0403" } }], "hid": [{ "vendorId": "1209" }] }',
    fix: 'Add "productId", and "serialNumber" for one device: { "usb": { "vendorId": "0403", "productId": "6001", "serialNumber": "A50285BI" } }, { "vendorId": "1209", "productId": "0001" }. Allow SK6011 once every device of the vendor is what you mean.',
  },
  {
    code: "SK6012",
    severity: "warning",
    title: 'a "permissions.usb" rule opens protected interfaces',
    explanation:
      'Interfaces of the audio, cdc, dfu, hid, mass-storage, printer, smart-card, video and wireless classes stay closed to `skathi:usb` unless a rule names the class in "protectedInterfaces". Each one reaches past another permission: mass-storage reads and writes the disk block by block, past "permissions.fs"; cdc talks to the serial port, past "permissions.serial"; hid reads the device\'s reports, past "permissions.hid", though keyboards, pointers, touch screens and security keys stay closed whatever the rules say; dfu replaces the device\'s firmware; smart-card talks to the card, PINs and keys included; audio and video record from microphones and cameras. The warning is reported where `skathi:usb` is imported.',
    example:
      '"permissions": { "usb": [{ "vendorId": "1209", "productId": "0001", "protectedInterfaces": ["mass-storage"] }] }',
    fix: 'Use the module meant for the class where there is one ("skathi:serial" for cdc, "skathi:hid" for hid, "skathi:fs" for a mounted disk), or drop the class from "protectedInterfaces". Allow SK6012 once the app needs the raw interface, as a firmware updater needs dfu.',
  },
  {
    code: "SK6013",
    severity: "warning",
    title: 'a literal address given to `TcpSocket.connect()` is not covered by "permissions.network"',
    explanation:
      'The `host` and `port` of the options are literals (or values whose types are unions of literals), and no rule of "permissions.network.tcp" covers them, so the call rejects with EFORBIDDEN. It is a warning, not an error: a program the app is embedded in gives its own rules with `Builder::allow_network`, which the check cannot see. A name and an address are different destinations: a rule for "plc.local" does not cover the address it resolves to, nor the other way round.',
    example:
      'await TcpSocket.connect({ host: "192.168.1.60", port: 502 }); // "permissions.network.tcp" lists "192.168.1.50:502"',
    fix: 'Add the destination, or a subnet or a name pattern that covers it, to "permissions.network.tcp": "192.168.1.0/24:502", "*.plant.local:1883".',
  },
  {
    code: "SK6014",
    severity: "warning",
    title: 'a "permissions.network" rule lets the app connect to any host',
    explanation:
      'A rule whose host is "*", "0.0.0.0/0" or "[::/0]", or "*." over a single label ("*.com", "*.local"), lets the app\'s code, and every package in it, connect to hosts on the internet and on the local network alike: other machines\' services, routers, printers. The rules are not a sandbox for fetch or WebSocket, which no rule limits, but they are what keeps a socket from reaching where the app was never meant to. The warning is reported where a socket class of `skathi:network` is imported. A suffix of two labels or more, such as "*.co.uk", is not reported, though it may be as wide.',
    example: '"permissions": { "network": { "tcp": ["*:443"] } }',
    fix: 'Name the hosts or subnets the app talks to: "broker.example.com:8883", "192.168.1.0/24:502", "*.plant.local:1883". Allow SK6014 once any host is what you mean, as in a terminal app that lets the user type an address.',
  },
  {
    code: "SK6015",
    severity: "error",
    title: "unsupported Web Crypto operation",
    explanation:
      "The host implements symmetric cryptography and hashing. Calling an unavailable method or choosing an algorithm that does not support the operation fails at runtime.",
    example: 'await crypto.subtle.digest("MD5", data)',
    fix: "Use a supported method and algorithm. See the SubtleCrypto web reference for the list.",
  },
  {
    code: "SK6016",
    severity: "warning",
    title: "P-256 is not recommended",
    explanation:
      'The security of the P-256 curve is under review, and no details have been published. Keys on it still work. Reported for a literal `namedCurve: "P-256"` or JWK `crv: "P-256"` passed to a SubtleCrypto method, in apps for an edition whose host implements ECDSA and ECDH. The host also logs the advice once, the first time the app uses such a key.',
    example: 'await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"])',
    fix: 'Use P-384, Ed25519 or ML-DSA for signatures and X25519 or ML-KEM for key agreement: { name: "ECDSA", namedCurve: "P-384" }, "Ed25519", "X25519". Allow SK6016 where a peer only speaks P-256.',
  },
  {
    code: "SK7001",
    severity: "error",
    title: "two `skathi:numeric` types meet in one operator",
    explanation:
      "`i8`…`u64`, `f16` and `f32` are numbers (`i64` and `u64` bigints) branded with their type. TypeScript accepts `a + b` for a `u8` and an `i32` because both are numbers, but the result is neither: it wraps at neither width, and the AOT compiler cannot pick one machine operation for it. As in Rust, one side has to be converted first. Reported for arithmetic, bitwise, shift and comparison operators and their compound assignments when the two sides have different `skathi:numeric` types; a plain `number` or a literal on one side is not reported.",
    example:
      'import { i32, u8 } from "skathi:numeric";\n\nconst level = u8(200);\nconst offset = i32(-5);\nconst sum = level + offset;',
    fix: "Convert one side with the other type's function: `i32(level) + offset`, or `i32.add(i32(level), offset)` for a sum that wraps as an `i32`.",
  },
  {
    code: "SK7002",
    severity: "error",
    firm: true,
    title: "the Simd.kernelF32, Simd.kernelF64 or Simd.kernelI32 callback cannot be compiled",
    explanation:
      "A kernel describes one f32, f64 or i32 expression over up to three inputs. Use at most 64 operations and 16 distinct numeric constants. Numbers can be operands, including in select() or dot(). They must fit the lane type. Call methods on kernel expressions and return a kernel expression or a single final reduction. Captures, control flow, side effects, unknown operations and incorrect argument counts prevent compilation.",
    example: "Simd.kernelF32((x, y) => Math.sqrt(x * x + y * y))",
    fix: "Use a synchronous expression or local const bindings followed by a return. Write Simd.kernelF32(x => x.mul(2).add(0.5)) to apply a constant scale and offset. For a changing scale, write Simd.kernelF32((x, scale) => x.mul(scale)) and pass the number to run().",
  },
  {
    code: "SK7003",
    severity: "error",
    firm: true,
    title: "a SIMD kernel or reduction receives the wrong arguments in run()",
    explanation:
      "A pointwise kernel takes the destination buffer first. A reduction returns a number and takes only inputs. Pass the inputs in order through the last one used. The first input must be a buffer. The second and third inputs can each be a buffer or a number. Buffer byte lengths must match and hold whole values, four bytes each for f32 and i32 or eight for f64. Float scalars must stay finite at the chosen precision. Integer scalars must fit a signed i32.",
    example: "const k = Simd.kernelF32((x, y) => x.add(y));\nk.run(dst, x);",
    fix: "Call k.run(dst, x, 2) to add two to every element, or k.run(dst, x, y) to add two buffers. For a reduction over two inputs, call k.run(x, y). Pass Float32Array for f32, Float64Array for f64 or Int32Array for i32. All three accept NativeBuffer.",
  },
  {
    code: "SK8001",
    severity: "error",
    title: 'sk.config.json "package" cannot be packaged as written',
    explanation:
      'A key of "package" has a value of the wrong type or shape, something a listed format needs is missing (an MSIX publisher, a reverse-DNS id), or a value would be refused by the system installing the package. `sk package` refuses to run until it is fixed; `check.allow` cannot hide it.',
    example:
      '"package": { "windows": { "formats": ["msix"], "msix": { "publisher": "CN=Example Ltd,O=Example Ltd" } } }',
    fix: "Change the key the message names as it says; the packaging guide shows a complete section.",
    firm: true,
  },
  {
    code: "SK8002",
    severity: "warning",
    title: 'sk.config.json "package" builds, but the package will lack something',
    explanation:
      "The packages can be written, but they will miss something users notice: no icon, a prerelease version that installers cannot tell from its release, a URL scheme only the installed package handles, or a device the app uses that the package does not declare.",
    example:
      '"package": { "windows": { "formats": ["msix"], "msix": { "publisher": "CN=Example Ltd" } } } with no icon anywhere',
    fix: "Add what the message names, or allow SK8002 for sk.config.json once the package is what you mean.",
  },
  {
    code: "SK8201",
    severity: "warning",
    title: "a DMG is made on macOS only",
    explanation:
      "A disk image is written, signed and notarised with macOS's own tools (hdiutil, codesign, notarytool), so `sk package` writes one only on a Mac. `sk check` reports it as a warning on other systems so an app that also ships for macOS still passes there; `sk package` for macOS refuses to run elsewhere.",
    example: '"platforms": ["windows", "macos"], checked on Windows',
    fix: "Run sk package for macOS on a Mac (a macOS CI runner works); allow SK8201 for sk.config.json to silence it elsewhere.",
  },
  {
    code: "SK8202",
    severity: "error",
    title: '"package.macos.dmg" has a value of the wrong type or range',
    explanation:
      "An option of the disk image is not what it takes: a size outside its range, a position that is not { x, y }, an unknown image format or notarisation settings of the wrong shape. `sk package` refuses to run until it is fixed.",
    example: '"dmg": { "iconSize": "big" }',
    fix: "Give the key the type and range the message names; the packaging guide shows a complete DMG section.",
    firm: true,
  },
  {
    code: "SK8203",
    severity: "error",
    title: "the DMG background image is missing or not a PNG or TIFF",
    explanation:
      'The image "package.macos.dmg.background" names is drawn behind the icons of the mounted disk image. It must exist, relative to the app root, and be a PNG or a TIFF.',
    example: '"dmg": { "background": "assets/dmg-background.jpg" }',
    fix: "Point it at a PNG or TIFF in the app (a <name>@2x.png beside a PNG is used on Retina displays), or remove the key.",
    firm: true,
  },
  {
    code: "SK8204",
    severity: "error",
    title: "a notarisation credential is written into sk.config.json",
    explanation:
      'An App Store Connect API key in sk.config.json ends up in the repository and in every copy of it. The key, its id and issuer are read from environment variables named as "env:NAME", or notarisation uses a keychain profile.',
    example: '"notarize": { "apiKey": "-----BEGIN PRIVATE KEY-----…", "apiKeyId": "ABC123", "apiIssuer": "…" }',
    fix: 'Write "apiKey": "env:NOTARY_KEY" (and the same for apiKeyId and apiIssuer) and set those variables where sk package runs, or use { "keychainProfile": "<profile>" }.',
    firm: true,
  },
  {
    code: "SK8205",
    severity: "error",
    title: "notarisation is asked for an app that is not signed with an identity",
    explanation:
      "Apple's notary service rejects an app signed ad hoc or not signed at all. Notarising the disk image needs the app signed with a Developer ID Application identity under the hardened runtime.",
    example:
      '"macos": { "sign": "-" }, "package": { "macos": { "dmg": { "notarize": { "keychainProfile": "notary" } } } }',
    fix: 'Set "macos.sign" to the Developer ID Application identity, or remove "notarize".',
    firm: true,
  },
  {
    code: "SK8208",
    severity: "warning",
    title: "a DMG layout setting has no effect",
    explanation:
      "The disk image is written, but part of its window layout is not what the config says: a background colour that the background image covers, or an icon placed outside the window, where nobody sees it.",
    example: '"dmg": { "background": "bg.png", "backgroundColor": "#ffffff" }',
    fix: "Remove the setting that has no effect, or move the icon inside the window's size.",
  },
];

export const REGISTRY: ReadonlyMap<string, CodeInfo> = new Map(CODES.map((c) => [c.code, c]));

/** Codes no longer reported because the feature now works; the numbers are not reused. */
export const RETIRED: ReadonlyMap<string, string> = new Map([
  ["SK4007", "every supported host renders what it warned about"],
  ["SK5005", "checkbox and radio inputs work, with v-model, bind:checked and bind:group"],
  ["SK5006", "Svelte `bind:value` on a `<select>` works"],
  ["SK5007", "`<TransitionGroup>` moves and Svelte's `animate:` play"],
  ["SK5014", "a Vue `<Transition>` waits for a CSS animation"],
]);

export function codeInfo(code: string): CodeInfo {
  const info = REGISTRY.get(code);
  if (!info) throw new Error(`unregistered check code ${code}`);
  return info;
}

export const ALL_CODES: readonly CodeInfo[] = CODES;
