export default {
  gallery: {
    title: "Six templates to start from. **Every pixel drawn by Skathi.**",
    label: "Templates",
    player: {
      name: "Music player",
      summary: "Svelte 5 · spectrum, aurora and glass in shaders",
      description:
        "The player template: a radial spectrum round the cover, recolouring with each track, and hearts when a song is liked",
    },
    draw: {
      name: "Drawing",
      summary: "Vue · pens, paint and layers, every stroke replayable",
      description:
        "The draw template replaying an artist's recording: a girl with purple hair and cat-ear headphones painted stroke by stroke, the toolbar switching tools and colours as the artist did",
    },
    weather: {
      name: "Weather",
      summary: "Vue 3 · sky, rain, lightning and frost in shaders",
      description:
        "The weather template: rain over a painted valley, a thunderstorm with lightning, then snow, with drops and frost on the glass panels",
    },
    sequencer: {
      name: "Drum machine",
      summary: "Svelte 5 · dials, keys and a meter in shaders",
      description:
        "The sequencer template: a drum machine playing a pattern, its keys flaring in the colour of each track as their steps sound, dials turned for drive and echo, and a second pattern taking over at the bar",
    },
    rv32: {
      name: "RISC-V workbench",
      summary: "Vue · an emulator and its debugger, running the Doom engine",
      description:
        "The rv32 template: a RISC-V emulator running a first-person shooter on its screen, the registers and the next instructions beside it, paused and stepped an instruction and a frame at a time",
    },
    fluidsim: {
      name: "Fluids",
      summary: "Vue · water, slime and lava simulated on the GPU",
      description:
        "The fluidsim template: water washing between dark rocks on a sandy shore, foaming round them, and a splash thrown up where the brush pushes it",
    },
  },
  madeWith: {
    title: "Made with Skathi. **Out in the world.**",
    source: "Source",
    github: "{app} on GitHub",
    invite: "Made something with Skathi? We would love to show it here.",
    submit: "Add your app",
    apps: {} as Record<string, { text: string; alt: string }>,
  },
  demo: {
    title: "Write a component. **Get a window.**",
    intro:
      "It is the Vue you already write: `ref`, templates, scoped styles, Pinia stores. Or Svelte 5 and its runes, from a template of its own.",
    render:
      "Skathi takes the tree the framework builds and draws it natively, so there is no DOM to ship and no browser to start. Save the file and the open window updates in place.",
    guide: "How the runtime works",
    label: "The component, in Vue or Svelte",
    window: "The window the component opens",
    greeting: "Hello from a native window",
    hint: "Click the button: the lines it runs light up.",
  },
  counter: {
    one: "Clicked {count} time",
    other: "Clicked {count} times",
  } as Partial<Record<Intl.LDMLPluralRule, string>> & { other: string },
  editor: {
    label: "Rich text and code",
    title: "A chat composer, a source file. **One element.**",
    intro:
      "`<sk-editor>` is a native editing element, not `contenteditable`. It owns the text, the caret, IME input and the undo history, and binds with `v-model`. A mention or a custom emoji is an atom: a real element of your component, in the line.",
    styles:
      "Marks such as bold and links move with the text. Decorations paint what the value does not hold: syntax colours, search hits, a spelling squiggle. `::mark()`, `::line()`, `::decoration()`, `::gutter` and `::line-number` style all of it from CSS.",
    guide: "The `<sk-editor>` element",
    chatVideo:
      "A chat composer: text is typed, a mention of Mira is inserted as a chip, a misspelled word gets a wavy underline, two words are made bold and pink, and undo steps back to the empty field",
    chatCaption:
      "A composer: a mention chip that is a real element, a squiggle under a typo, bold and a colour mark, then undo back to empty.",
    codeVideo:
      "A code editor with line numbers, green and blue diff lines and a breakpoint dot in the gutter; a long line scrolls sideways while the gutter stays, a search highlights every match, the view scrolls fast through thousands of lines and jumps to line 100,000 and back",
    codeCaption:
      "The same element with `white-space: pre`: a gutter with diff markers, rounded search hits, and a jump to line 100,000.",
    performance: "A long file costs what is on screen",
    performanceDetail:
      "Lines out of view keep an estimated height until they scroll in. On a 6,000-line file the first frame takes 5.9 ms against 213. Debug builds, one machine.",
    allLines: {
      name: "All lines",
      how: "every line laid out",
    },
    visibleLines: {
      name: "On screen",
      how: "the lines in view",
    },
    firstFrame: "First frame of a 100,000-line file",
    slowestScroll: "Slowest scroll step",
  },
};
