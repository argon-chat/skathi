import charts from "./charts";
import examples from "./examples";
import controls from "./controls";
import native from "./native";
import toolchain from "./toolchain";

export default {
  article: {
    source: "Source:",
    tutorial: "Tutorial",
    contents: "On this page",
    overview: "Overview",
    related: "Related guides",
    download: "Download Markdown",
    controls,
  },
  common: {
    home: "Skathi home",
    github: "Skathi on GitHub",
    skip: "Skip to content",
    getStarted: "Get started",
    star: "Star on GitHub",
    copyCommand: "Copy the command",
    copy: "Copy",
    copied: "Copied!",
    copyFailed: "Press Ctrl C",
    language: "Choose language",
    theme: {
      label: "Color theme",
      light: "Light theme",
      dark: "Dark theme",
      system: "System theme",
    },
  },
  nav: {
    site: "Site",
    docs: "Docs",
    blog: "Blog",
    compare: "Compare",
  },
  footer: {
    learn: "Learn",
    introduction: "Introduction",
    quickStart: "Quick start",
    bestPractices: "Best practices",
    editions: "Editions",
    comparison: "Compared with others",
    reference: "Reference",
    app: "App API",
    elements: "Elements",
    embedding: "Embedding",
    devtools: "Devtools",
    project: "Project",
    releases: "Releases",
    issues: "Issues",
    tagline: "Native by nature.",
    about: "Desktop apps from Vue and Svelte, rendered natively, without a browser.",
    rss: "Blog RSS feed",
  },
  meta: {
    title: "Skathi · Vue and Svelte desktop apps without Electron",
    description:
      "Native desktop apps from Vue 3 or Svelte 5 and TypeScript, with no Electron and no webview: a GPU renderer and JavaScriptCore, for Windows, macOS and Linux.",
    category: "Desktop application framework",
    requirements: "Bun 1.5 or later",
    keywords: "Electron alternative, Tauri alternative, Vue desktop app, Svelte desktop app, native desktop framework",
  },
  hero: {
    release: "Release notes",
    heading: "Desktop apps from Vue, **without a browser.**",
    lead: "Write Vue 3 or Svelte 5 components in TypeScript. Skathi [renders them on the GPU](/architecture/) on Windows, macOS and Linux. Run scripts in JavaScriptCore, or [compile them ahead of time](/guides/aot/) for Windows x64, Linux x64 and macOS arm64.",
  },
  bench: {
    label: "Skathi, Electron and Tauri, measured",
    call: {
      gain: "up to 18,000× faster",
      tab: "Native call",
      title: "Calling Rust from the app",
      unit: "microseconds per add(a, b) · lower is better",
      skathi: "in the same process",
      electron: "IPC to the main process",
      tauri: "IPC to the app process",
    },
    bytes: {
      gain: "no copy",
      tab: "1 MiB buffer",
      title: "Passing 1 MiB to native code",
      unit: "milliseconds · lower is better",
      skathi: "a &[u8], read in place",
      electron: "a structured clone",
      tauri: "an ArrayBuffer as a raw body",
    },
    memory: {
      gain: "up to 3× less",
      tab: "Memory",
      title: "Working set of the running app",
      unit: "MiB, all processes · lower is better",
      skathi: "1 process",
      electron: "4 processes",
      tauri: "7 processes",
    },
    runtimes: {
      gain: "1,000 rows",
      tab: "AOT",
      title: "Skathi memory at idle",
      unit: "Private working set in MiB · lower is better",
      jsc: "JavaScriptCore",
      legacy: "JavaScriptCore (legacy)",
      mini: "Rust runtime",
      setup: "One Vue app · Windows 11 x64, Ryzen 9 9950X · medians of 3 · 29 December 2026",
    },
    setup: "The same Vue app in each framework · Windows 11 x64, Ryzen 9 9950X · medians of 5 · 22 November 2026",
    method: "How it was measured",
    reproduce: "reproduce",
  },
  features: {
    heading: "Everything a desktop app needs, and nothing a browser brings.",
    coverage:
      "Bringing an app over? The [CSS coverage](/css/) and the [web platform coverage](/web-platform/) say what works and what does not.",
    gpu: {
      title: "Rendered on the GPU",
      text: "Layout by Taffy, painting by gpui on Direct3D, Metal or Vulkan. No WebView, and no Chromium in your bundle.",
    },
    frameworks: {
      title: "Vue 3 and Svelte 5",
      text: "Single-file components, the Composition API, Pinia, Vue Router and Tailwind. Or Svelte 5, from its own template.",
    },
    web: {
      title: "Web APIs, written in Rust",
      text: "Skathi runs your script in JavaScriptCore by default. Rust provides fetch, IndexedDB, Web Animations, Pointer Lock and View Transitions.",
    },
    devtools: {
      title: "Hot reload and devtools",
      text: "Save a .vue, .ts or .css file and the window updates in place. F12 opens devtools with elements, performance and effects.",
    },
    effects: {
      title: "GPU effects",
      text: "Write shaders in Slang and attach them to any element: liquid glass, ripples, snow, shatter, and cross-fades between them.",
    },
    packaging: {
      title: "One app to ship",
      text: "A single executable on Windows, an .app on macOS, an AppImage on Linux. Nothing else to install.",
    },
  },
  steps: {
    heading: "Three steps from idea to app.",
    prerequisite: "Install Bun 1.5 or later first. ",
    guide: "System requirements and setup",
    create: {
      label: "Create",
      text: "Pick a template: the showcase, a minimal app, or Svelte.",
    },
    develop: {
      label: "Develop",
      text: "Open the project folder, install dependencies and start the app. The native window updates as you edit.",
      tags: ["Hot reload", "F12 devtools", "Effects panel"],
    },
    ship: {
      label: "Ship",
      text: "A release build for this OS, ready to hand out.",
    },
  },
  cta: {
    heading: "Your next desktop app **starts here.**",
    guide: "Get started",
    license: "MIT or Apache-2.0",
    platforms: "Windows, macOS and Linux",
    installs: "installs from npm",
  },
  charts,
  examples,
  toolchain,
  native,
};
