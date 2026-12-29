export default {
  isolates: {
    label: "Isolates",
    title: "Run their code. **Keep your app.**",
    overview:
      "A plugin someone else wrote, a user's macro, a snippet a model just produced: sooner or later an app runs code it did not ship. An isolate gives that code a JavaScript world of its own, with its own globals and nothing else. No `fetch`, no files, none of your objects.",
    limits:
      "You open the doors it needs, set a memory and a time limit, and can stop it in the middle of a loop. How far it stands from your app is one option.",
    guide: "Isolates guide",
    levelsLabel: "The three isolation levels",
    levels: {
      low: {
        title: "Low: a realm",
        text: "In the app's VM. Up to 256 small scripts at once.",
      },
      moderate: {
        title: "Moderate: a VM",
        text: "Its own heap and thread. A stuck script holds no frame.",
      },
      max: {
        title: "Max: a process",
        text: "A crash or a memory blowout stays in the helper.",
      },
    },
    codeComment: "The extension can import host:notes and reach one API. Nothing else.",
    grantsTitle: "Only the doors you open",
    grantsIntro:
      "Each option of `create()` is one door. Leave it out and the global is absent, or the import fails to link.",
    grants: {
      expose: "Your own functions, imported as host: modules",
      modules: "Standard and native modules, by name",
      fs: "One file or one folder tree, to read or to write",
      net: "fetch, WebSocket and TCP, by URL pattern",
      storage: "localStorage, sessionStorage and IndexedDB of its own",
      partition: "Cookies, storage and cache that outlive it, never the app's",
      limits: "Memory, and time for any one task",
    },
  },
  surface: {
    title: "Your renderer's frames, **composited into the UI.**",
    overview:
      "`<sk-surface>` shows what native code draws: a video player built on libmpv, a game engine's viewport, a renderer in another process. It is an ordinary element, so `object-fit`, `border-radius`, clipping, transforms, opacity and z-order apply, and your Vue or Svelte controls sit on top of it. No second window glued over the first.",
    present:
      "Your program presents frames by name, from the thread that renders. A present stores the frame and returns: nothing waits for the UI, and a frame no one can see costs no upload.",
    guide: "Native frames",
    codeComment: "nothing on screen shows it: render nothing",
    player: {
      title: "player",
      description: "A frame from a native renderer, with rounded corners, under the app's playback controls",
      caption:
        "The frame comes from your renderer. The controls are Vue elements over it, and the rounded corners are `border-radius`.",
    },
    timeline: {
      title: "Presented, or Dropped and why",
      events:
        "Every frame gets exactly one event, in order: `Presented` with the refresh it first showed on, or `Dropped` as `Superseded`, `Hidden`, `DeviceLost` or `Closed`. A player keeps its clock against the screen, and mpv's display-sync hears each real flip.",
      refreshes: "{count} refreshes",
      example:
        "24 fps on a 165 Hz screen, from Skathi's surface example: each frame `Presented`, held for 7, 7, 7, 7, 7, 7, 7 and 6 refreshes.",
    },
    display: {
      headroom: "the brightest value the screen shows now; 1.0 is SDR white",
      potentialHeadroom: "the brightest it can show; on a Mac, at full brightness",
      sdrWhiteNits: "the SDR white the user picked, in Windows' HDR mode",
      hdr: "Windows' HDR mode is on, or the Mac screen has EDR headroom",
      refreshRate: "the screen's rate, in Hz",
      variableRefresh: "ProMotion or Adaptive-Sync, on macOS",
    },
    displayNote:
      "The producer reads the same through `surface.info()`, with the last vblank and the refresh period. CSS [`dynamic-range-limit`](/css/dynamic-range-limit/) reaches it too: `content_headroom()` is how bright a frame should get.",
    sources: {
      title: "Frames from whatever renders them",
      description:
        "On Windows and macOS a frame never leaves the GPU. The surface copies it and gives the texture back.",
      direct3d12: "Direct3D 12, with a fence",
      sharedHandles: "shared handles from another device or process",
      vulkan: "Vulkan, through a shared texture",
      pixelBuffers: "CVPixelBuffers from VideoToolbox, AVFoundation or ScreenCaptureKit",
      everywhere: "Everywhere",
      cpuBgra: "CPU BGRA and BGRX",
      cpuHalfFloats: "CPU half floats",
      linux: "Linux: CPU frames",
    },
    hdr: {
      title: "Half-float frames, shown in HDR.",
      rangeLabel:
        "Values from 0 to 1.0 show everywhere; values above 1.0 show up to the screen's headroom on an HDR display",
      sdrRange: "0 to 1.0: shown everywhere",
      hdrRange: "above 1.0: up to the screen's headroom, on an HDR display",
      format:
        "Set a surface to `Rgba16Float` and it takes FP16 frames in linear extended sRGB, from the CPU or the GPU. SDR content comes out exactly as on the 8-bit path. On an SDR screen highlights above SDR white clip.",
      output:
        "On an HDR display the window switches to HDR output while such a surface is visible, and highlights reach the screen's headroom, capped per element by `dynamic-range-limit`. The rest of the window stays at SDR white. A player that sizes its output to `content_headroom()` gets the right peak on both.",
      platforms:
        "GPU frames on Windows and macOS, CPU frames on Linux. HDR output on Windows and macOS; Linux windows stay SDR.",
    },
  },
  layer: {
    label: "Native layer",
    title: "Your own swap chain, **under the page.**",
    overview:
      "A surface takes your frames into the page. Some programs must present by themselves: a player with its own swap chain and HDR output, a game view, a map. `<sk-layer>` shows that native layer under the page, where the element is. The element paints nothing: CSS places it, its ancestors clip it, `border-radius` rounds it, and the page's translucent controls draw over the picture.",
    placement:
      "Your layer hears where to go from the paint that draws its element, so the two move in the same frame. When the window rebuilds what it composes with, or the view moves to another window, Skathi attaches it again.",
    guide: "A native layer under the page",
    diagram: {
      description:
        "Three planes pulled apart, then pressed into one frame: your native picture at the bottom, the page with a rounded hole where the sk-layer element is, and the page's title and controls on top",
      chip: "native layer",
      title: "Drawn by your renderer",
      uiLabel: "The page's UI",
      ui: "text and controls, drawn over the picture",
      page: "placed, clipped and rounded by CSS",
      nativeLabel: "Your layer",
      native: "a swap chain, a game view, a map",
    },
    video: {
      description:
        "A moving plasma picture drawn by native code fills a rounded card under the page's chips and title; the card shrinks to a circle and the picture follows its edge, the element is set to display none and the picture disappears, then the wide card comes back",
      caption:
        "The picture is the embedder's; the chips, the title and the buttons are the page's. The layer follows its element to a circle and hides with `display: none`.",
    },
    comments: {
      player: "your visual, swap chain, view",
      attach: "Move the layer into this window.",
      show: "show at at.bounds, clipped to at.clip",
      hide: "hide",
    },
    attach: "the window the layer goes in: first paint, a new window, a rebuilt compositor",
    place: "bounds, clip, corner radii, scale and opacity, before the frame is presented; `None` hides it",
  },
};
