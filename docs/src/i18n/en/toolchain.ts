export default {
  shading: {
    label: "Shading",
    title: "Shaders, **straight from CSS.**",
    intro:
      "An effect is one Slang file in `shaders/`. Skathi compiles it for Direct3D, Vulkan and Metal and hands it to CSS as a custom property: parameters are arguments, and a transition on `--shading` blends between them, or between two different effects.",
    features: [
      "On an element, behind it, or over the whole window",
      "The pointer, a clock, colours, lengths and textures as parameters",
      "Multi-pass and feedback effects",
      "An Effects panel in the devtools, with controls for every parameter",
    ],
    showcase: "In the showcase template",
    lens: {
      alt: "A liquid glass lens refracting the word refraction and two coloured discs",
      caption: "`lens` reads the backdrop: liquid glass that bends what is behind it",
    },
    nebula: {
      alt: "An animated blue and violet nebula with twinkling stars",
      caption: "`nebula` is animated: domain-warped noise, redrawn every frame",
    },
  },
  aot: {
    label: "Ahead-of-time compilation",
    title: "Your TypeScript, **compiled to machine code.**",
    intro:
      "A release build can skip the JavaScript engine's warm-up. `sk publish --aot` takes the production bundle through Bun's frontend into an intermediate representation, compiles that to native code, and stamps the image into the app. The host runs it instead of parsing and interpreting the bundle.",
    check:
      "`sk check` looks for code that could break or slow down under AOT. It checks your dependencies too and reports how much of the code has types.",
    support:
      "[Mini AOT](/guides/aot/) runs native images without shipping JavaScriptCore. Build on Windows x64 or use the local toolchain on Linux x64 or Apple silicon.",
    pipeline: {
      label: "How an AOT build is made",
      components: "Components and TypeScript",
      bundle: {
        title: "Production bundle",
        detail: "tree-shaken, minified",
      },
      ir: {
        title: "Intermediate representation",
        detail: "Bun's AOT frontend",
      },
      machineCode: {
        title: "Machine code",
        detail: "a native image inside the app",
      },
    },
  },
  simd: {
    title: "SIMD, from JavaScript",
    intro:
      "`skathi:intrinsics` hands a whole typed array to a native loop. A kernel fuses several operations into one pass. AOT can compile your formula to AVX2 on Windows and Linux x64 or NEON on Apple silicon.",
    formula: "`√(x² + y²)` over a million pairs",
    loop: {
      name: "A JavaScript loop",
      how: "one pair a turn",
    },
    calls: {
      name: "Four Simd calls",
      how: "four passes, two scratch arrays",
    },
    kernel: {
      name: "One kernel",
      how: "one pass, eight floats a step",
    },
    guide: "SIMD guide",
    comments: {
      length: "Described once, run as one native loop.",
      distance: "One number back, with no array in between.",
    },
  },
  embed: {
    title: "Embed it in Rust. **Call Rust like a module.**",
    intro:
      "The `skathi` crate runs the whole engine inside your executable, on a thread of its own, and `main` stays yours. Mark an `impl` block `#[skathi::module]` and the app imports its methods from `native:notes`. Values cross straight between Rust and the engine with no JSON in between, and a `&[u8]` reads the app's bytes where they are.",
    types:
      "A `pub fn` returns its value inside the call, a `#[task]` runs on a worker and returns a promise, and events reach `on` from any thread. `sk types --exe` asks your exe for its modules and writes the app's `.d.ts`, so a renamed field fails the type check, not a user. Not writing Rust? The same engine ships as a C library and as a .NET SDK with typed C# modules.",
    guide: "Embedding guide",
    modules: "Native modules",
    dotnet: ".NET host",
    notes: {
      search: "Search notes",
      count: "{found} of {total}",
      generated: "written by sk types --exe",
    },
    calls: {
      title: "A call into native code, measured",
      intro:
        "The same app built three times, on one machine. Drawn to scale: Skathi's bars are a fraction of a pixel wide, so they show as a dot.",
      add: "add(a, b), one call",
      bytes: "1 MiB of bytes into native code",
      comparison: "Skathi, Electron and Tauri side by side",
    },
    builds: {
      title: "Only the features you use",
      intro:
        "Each subsystem is a Cargo feature. One that is off takes its crates out of the build and leaves the app a truthful answer: `navigator.gpu` is undefined, a `<video>` is an empty box that warns once.",
      defaults: {
        label: "Every default feature",
        detail: "459 crates",
      },
      minimal: "361 crates",
      reduced: {
        label: "the same, plus icu-root and no-devtools",
        detail: "root ICU locale, no inspector",
      },
      note: "The exe of a minimal embedder, Windows x64, size profile.",
    },
  },
};
