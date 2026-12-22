/** `[id, style, ...children]`; every box is a border-box `<div>`. */
export type Box = [id: string, style: string, ...children: Box[]];

export type Case = {
  name: string;
  tree: Box[];
  /** Boxes whose rectangles are compared. */
  watch: string[];
  /** `[id, left, top]` scrolled after the boxes were first shown. */
  scroll?: [string, number, number][];
  /** Where the anchor of a {@link path} is moved to by scrolling, one step after another. */
  tops?: number[];
  /** `[id, style]` appended to a box's style afterwards. */
  change?: [string, string][];
};

const STAGE = "position: relative; width: 800px; height: 600px";
const stage = (...children: Box[]): Box[] => [["stage", STAGE, ...children]];
const anchor = (style = ""): Box => [
  "anchor",
  `position: absolute; left: 300px; top: 200px; width: 100px; height: 40px; anchor-name: --a; ${style}`,
];
const box = (style: string, ...children: Box[]): Box => ["box", `position: absolute; ${style}`, ...children];
const SIZE = "width: 60px; height: 30px";

const one = (name: string, style: string, more?: Partial<Case> & { anchor?: string; inside?: Box[] }): Case => {
  const { anchor: anchorStyle, inside, ...rest } = more ?? {};
  return { name, tree: stage(anchor(anchorStyle), box(style, ...(inside ?? []))), watch: ["box"], ...rest };
};

const AREAS = [
  "top",
  "bottom",
  "left",
  "right",
  "center",
  "span-all",
  "top left",
  "bottom right",
  "bottom span-right",
  "bottom span-left",
  "top center",
  "center right",
  "span-top right",
  "left span-bottom",
  "span-top",
  "span-bottom span-left",
  "block-end inline-start",
  "start end",
  "end",
  "span-start",
  "x-start y-end",
  "self-block-start self-inline-end",
  "center span-all",
];

/** An anchor in a scroller, and a box beside the scroller. */
const scroller = (style: string, more = ""): Box[] =>
  stage(
    [
      "port",
      `position: absolute; left: 100px; top: 100px; width: 300px; height: 200px; overflow: scroll; scrollbar-width: none; ${more}`,
      [
        "content",
        "position: relative; width: 600px; height: 800px",
        ["anchor", "position: absolute; left: 80px; top: 120px; width: 100px; height: 40px; anchor-name: --a"],
      ],
    ],
    box(style),
  );

/** A box beside a tall scroller, whose anchor goes to each of `tops`. */
const path = (name: string, style: string, tops: number[], more?: Partial<Case>): Case => ({
  name,
  tree: stage(
    [
      "port",
      "position: absolute; left: 0; top: 0; width: 400px; height: 600px; overflow: scroll; scrollbar-width: none",
      [
        "long",
        "height: 3000px; padding-top: 900px",
        ["anchor", "width: 100px; height: 40px; margin-left: 100px; anchor-name: --a"],
      ],
    ],
    box(`position-anchor: --a; width: 60px; height: 100px; ${style}`),
  ),
  watch: ["box"],
  tops,
  ...more,
});

/** Scrolls the anchor of a {@link path} to `top`. */
export const toTop = (top: number): [string, number, number] => ["port", 0, 900 - top];

export const cases: Case[] = [
  ...AREAS.map((area) => one(`area ${area}`, `position-anchor: --a; position-area: ${area}; ${SIZE}`)),
  one("area sizes to its content", "position-anchor: --a; position-area: bottom", {
    inside: [["in", "width: 90px; height: 20px"]],
  }),
  one("area stretch", "position-anchor: --a; position-area: bottom right; align-self: stretch; justify-self: stretch"),
  one("area percentages", "position-anchor: --a; position-area: bottom right; width: 50%; height: 25%"),
  one("area max-height", "position-anchor: --a; position-area: bottom; width: 60px; height: 900px; max-height: 100%"),
  one("area insets", `position-anchor: --a; position-area: bottom right; inset: 10px; ${SIZE}`),
  one("area one inset", `position-anchor: --a; position-area: top left; left: 10px; ${SIZE}`),
  one("area one inset, spanning", `position-anchor: --a; position-area: bottom; right: 10px; ${SIZE}`),
  one("area margin", `position-anchor: --a; position-area: top; margin: 4px 8px 12px 16px; ${SIZE}`),
  one("area auto margin", `position-anchor: --a; position-area: bottom right; margin: auto; ${SIZE}`),
  one("area align start", `position-anchor: --a; position-area: top; align-self: start; justify-self: end; ${SIZE}`),
  one("area wider than its room", "position-anchor: --a; position-area: bottom span-right; width: 600px; height: 30px"),
  one("area taller than its room", "position-anchor: --a; position-area: top; width: 60px; height: 260px"),
  one("area larger than the block", "position-anchor: --a; position-area: top; width: 60px; height: 700px"),
  one(
    "area unsafe",
    "position-anchor: --a; position-area: bottom span-right; justify-self: unsafe start; width: 600px; height: 30px",
  ),
  one(
    "area safe",
    "position-anchor: --a; position-area: bottom left; justify-self: safe end; width: 400px; height: 30px",
  ),
  one("area without an anchor", `position-anchor: --none; position-area: bottom; left: 20px; top: 30px; ${SIZE}`),
  one("area at the edge", `position-anchor: --a; position-area: bottom; ${SIZE}`, { anchor: "left: -20px" }),
  one("area outside", `position-anchor: --a; position-area: left; ${SIZE}`, { anchor: "left: -150px" }),
  one("area with anchor()", `position-anchor: --a; position-area: bottom right; left: anchor(left); ${SIZE}`),

  one("anchor sides", `top: anchor(--a bottom); left: anchor(--a right); ${SIZE}`),
  one("anchor sides from the end", `bottom: anchor(--a top); right: anchor(--a left); ${SIZE}`),
  one("anchor inside", `position-anchor: --a; top: anchor(inside); left: anchor(outside); ${SIZE}`),
  one("anchor percentages", `position-anchor: --a; top: anchor(25%); right: anchor(25%); ${SIZE}`),
  one("anchor logical", `position-anchor: --a; bottom: anchor(start); right: anchor(self-end); ${SIZE}`),
  one("anchor in calc", `position-anchor: --a; top: calc(anchor(bottom) + 5% - 4px); left: anchor(center); ${SIZE}`),
  one("anchor on both sides", "position-anchor: --a; inset: anchor(bottom) anchor(right) 20px anchor(left)"),
  one("anchor fallback", `top: anchor(--none bottom, 12px); left: anchor(--a top, 10%); ${SIZE}`),
  one("anchor unresolved", `margin: 5px; top: anchor(--none bottom); left: anchor(--a top); ${SIZE}`),
  one("anchor static axis", `top: anchor(--a bottom); ${SIZE}`),
  one("anchor alignment", `position-anchor: --a; inset: 0 anchor(right) anchor(top) 0; place-self: end; ${SIZE}`),
  one("anchor auto margins", `position-anchor: --a; inset: anchor(bottom) 0 0 anchor(left); margin: auto; ${SIZE}`),

  one(
    "anchor-size",
    "position-anchor: --a; top: 0; left: 0; width: anchor-size(width); height: anchor-size(--a width)",
  ),
  one(
    "anchor-size bounds",
    "position-anchor: --a; top: 0; left: 0; width: 500px; max-width: calc(anchor-size() * 1.5); min-height: anchor-size(block)",
  ),
  one(
    "anchor-size margin",
    `position-anchor: --a; top: anchor-size(height); left: 0; margin-left: anchor-size(width); ${SIZE}`,
  ),
  one("anchor-size fallback", "top: 0; left: 0; width: anchor-size(--none width, 33px); height: 10px"),

  one("anchor-center", `position-anchor: --a; justify-self: anchor-center; top: anchor(bottom); ${SIZE}`),
  one("anchor-center both", `position-anchor: --a; place-self: anchor-center; ${SIZE}`),
  one("anchor-center wide", "position-anchor: --a; justify-self: anchor-center; top: 0; width: 500px; height: 30px", {
    anchor: "left: 100px",
  }),
  one("anchor-center insets", `position-anchor: --a; justify-self: anchor-center; top: 0; left: 340px; ${SIZE}`),
  one(
    "anchor-center unsafe",
    "position-anchor: --a; justify-self: unsafe anchor-center; top: 0; width: 300px; height: 9px",
    {
      anchor: "left: 10px",
    },
  ),
  one(
    "anchor-center safe",
    "position-anchor: --a; justify-self: safe anchor-center; top: 0; width: 300px; height: 9px",
    {
      anchor: "left: 10px",
    },
  ),
  one("anchor-center without an anchor", `place-self: anchor-center; inset: 0; ${SIZE}`),

  {
    name: "containing block with borders",
    tree: stage([
      "block",
      "position: absolute; left: 50px; top: 60px; width: 400px; height: 300px; border: 10px solid; padding: 20px",
      ["anchor", "margin: 40px; width: 100px; height: 40px; anchor-name: --a"],
      ["plain", "padding: 7px", box(`position-anchor: --a; position-area: right bottom; ${SIZE}`)],
    ]),
    watch: ["anchor", "box"],
  },
  {
    name: "the last of several",
    tree: stage(
      ["first", "width: 100px; height: 40px; anchor-name: --a"],
      ["second", "width: 120px; height: 40px; anchor-name: --a"],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
      ["third", "width: 140px; height: 40px; anchor-name: --b, --a"],
    ),
    watch: ["box"],
  },
  {
    name: "an out-of-flow anchor after the box",
    tree: stage(
      ["first", "width: 100px; height: 40px; anchor-name: --a"],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
      ["second", "position: absolute; left: 300px; width: 140px; height: 40px; anchor-name: --a"],
    ),
    watch: ["box"],
  },
  {
    name: "an anchor in a positioned box after the box",
    tree: stage(box(`top: anchor(--a bottom, 77px); left: 0; ${SIZE}`), [
      "later",
      "position: relative; top: 9px",
      ["anchor", "width: 100px; height: 40px; anchor-name: --a"],
    ]),
    watch: ["box"],
  },
  {
    name: "the nearest ancestor",
    tree: stage(
      [
        "outer",
        "width: 300px; height: 200px; anchor-name: --a",
        [
          "inner",
          "margin: 20px; width: 100px; height: 40px; anchor-name: --a",
          box(`position-anchor: --a; position-area: right; ${SIZE}`),
        ],
      ],
      ["later", "width: 500px; height: 20px; anchor-name: --a"],
    ),
    watch: ["box"],
  },
  {
    name: "the containing block is no anchor",
    tree: stage([
      "block",
      "position: relative; width: 300px; height: 200px; anchor-name: --a",
      box(`top: anchor(--a bottom, 5px); left: 0; ${SIZE}`),
    ]),
    watch: ["box"],
  },
  {
    name: "an anchor in a sibling containing block",
    tree: stage(
      ["left", "position: absolute; left: 20px; top: 30px", ["anchor", "width: 100px; height: 40px; anchor-name: --a"]],
      [
        "right",
        "position: absolute; left: 400px; top: 100px; width: 200px; height: 200px",
        box(`top: anchor(--a bottom); left: anchor(--a right); ${SIZE}`),
      ],
    ),
    watch: ["box"],
  },
  {
    name: "anchor-scope",
    tree: stage(
      ...[1, 2, 3].map((i): Box => [
        `row${i}`,
        "height: 50px; anchor-scope: --a",
        [`anchor${i}`, `width: ${i * 40}px; height: 20px; anchor-name: --a`],
        [`box${i}`, `position: absolute; position-anchor: --a; position-area: right; ${SIZE}`],
      ]),
      box(`top: anchor(--a bottom, 400px); left: 0; ${SIZE}`),
    ),
    watch: ["box1", "box2", "box3", "box"],
  },
  {
    name: "an anchor without a box",
    tree: stage(
      ["shown", "width: 100px; height: 40px; anchor-name: --a"],
      ["hidden", "display: none; width: 100px; height: 40px; anchor-name: --a"],
      ["under", "display: none", ["inside", "width: 100px; height: 40px; anchor-name: --a"]],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
    ),
    watch: ["box"],
  },
  {
    name: "match-parent",
    tree: stage(anchor(), [
      "menu",
      "position: absolute; position-anchor: --a; position-area: bottom; width: 200px; height: 100px",
      ["sub", "position: fixed; position-anchor: match-parent; position-area: top; width: 60px; height: 30px"],
    ]),
    watch: ["menu", "sub"],
  },
  {
    name: "a chain",
    tree: stage(
      anchor(),
      box(`anchor-name: --b; position-anchor: --a; position-area: bottom; ${SIZE}`),
      ["next", `position: absolute; position-anchor: --b; position-area: right; ${SIZE}`],
      ["last", `position: absolute; top: anchor(--b bottom); left: anchor(--a left); ${SIZE}`],
    ),
    watch: ["box", "next", "last"],
  },
  {
    name: "a fixed box",
    tree: stage(
      ["gap", "height: 100px"],
      ["shift", "position: relative; left: 30px", ["anchor", "width: 100px; height: 40px; anchor-name: --a"]],
      [
        "clip",
        "position: absolute; left: 500px; top: 20px; width: 50px; height: 50px; overflow: hidden",
        ["box", `position: fixed; position-anchor: --a; position-area: bottom right; ${SIZE}`],
      ],
    ),
    watch: ["box"],
  },
  one("a moved anchor", `position-anchor: --a; position-area: bottom; ${SIZE}`, {
    anchor: "transform: translate(30px, 20px)",
  }),
  one("a scaled anchor", "position-anchor: --a; position-area: bottom; width: anchor-size(width); height: 30px", {
    anchor: "transform: scale(2)",
  }),
  {
    name: "a moved containing block",
    tree: stage([
      "block",
      "width: 400px; height: 300px; transform: translate(50px, 70px)",
      ["anchor", "width: 100px; height: 40px; anchor-name: --a"],
      box(`position-anchor: --a; position-area: bottom right; ${SIZE}`),
    ]),
    watch: ["box"],
  },
  {
    name: "area beside a scroller",
    tree: scroller(`position-anchor: --a; position-area: bottom; ${SIZE}`),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "insets beside a scroller",
    tree: scroller(`position-anchor: --a; top: anchor(bottom); left: 10px; ${SIZE}`),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "a named anchor scrolled",
    tree: scroller(`top: anchor(--a bottom); left: anchor(--a right); ${SIZE}`),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "a stretched box keeps its size while scrolling",
    tree: scroller("position-anchor: --a; position-area: bottom; align-self: stretch; width: 60px"),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "both edges in different scrollers",
    tree: scroller("position-anchor: --a; top: anchor(bottom); bottom: 0; left: 0; width: 60px"),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "inside the scroller",
    tree: stage([
      "port",
      "position: relative; width: 300px; height: 200px; overflow: scroll; scrollbar-width: none",
      [
        "content",
        "width: 600px; height: 800px",
        ["anchor", "margin: 300px; width: 100px; height: 40px; anchor-name: --a"],
      ],
      box(`position-anchor: --a; position-area: bottom; ${SIZE}`),
      ["other", `position: absolute; position-anchor: --a; position-area: right; justify-self: end; ${SIZE}`],
    ]),
    watch: ["anchor", "box", "other"],
    scroll: [["port", 100, 250]],
  },
  {
    name: "nested scrollers",
    tree: stage(
      [
        "outer",
        "position: absolute; left: 50px; top: 50px; width: 400px; height: 300px; overflow: scroll; scrollbar-width: none",
        [
          "wide",
          "width: 700px; height: 900px",
          [
            "inner",
            "width: 300px; height: 250px; overflow: scroll; scrollbar-width: none",
            [
              "deep",
              "width: 500px; height: 700px",
              ["anchor", "margin: 60px; width: 100px; height: 40px; anchor-name: --a"],
            ],
          ],
        ],
      ],
      box(`position-anchor: --a; position-area: bottom right; ${SIZE}`),
    ),
    watch: ["anchor", "box"],
    scroll: [
      ["outer", 10, 20],
      ["inner", 5, 30],
    ],
  },
  {
    name: "a sticky anchor",
    tree: stage(
      [
        "port",
        "position: absolute; left: 50px; top: 50px; width: 300px; height: 200px; overflow: scroll; scrollbar-width: none",
        [
          "content",
          "height: 900px",
          ["gap", "height: 60px"],
          ["anchor", "position: sticky; top: 10px; width: 100px; height: 40px; anchor-name: --a"],
        ],
      ],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
    ),
    watch: ["anchor", "box"],
    scroll: [["port", 0, 120]],
  },
  {
    name: "a fixed box follows a scroller",
    tree: scroller(`position: fixed; position-anchor: --a; position-area: bottom right; ${SIZE}`),
    watch: ["anchor", "box"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "a chain through a scroller",
    tree: [
      [
        "stage",
        STAGE,
        ...(scroller(`anchor-name: --b; position-anchor: --a; position-area: bottom; ${SIZE}`)[0]!.slice(2) as Box[]),
        ["next", `position: absolute; position-anchor: --b; position-area: right; ${SIZE}`],
      ],
    ],
    watch: ["box", "next"],
    scroll: [["port", 30, 70]],
  },
  {
    name: "an anchor scrolled far out of view",
    tree: stage(
      [
        "port",
        "position: absolute; left: 50px; top: 50px; width: 300px; height: 200px; overflow: scroll; scrollbar-width: none",
        ...Array.from({ length: 80 }, (_, i): Box => [
          `row${i}`,
          "height: 40px",
          [`cell${i}`, `width: 100px; height: 20px${i === 2 ? "; anchor-name: --a" : ""}`],
        ]),
      ],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
    ),
    watch: ["cell2", "box"],
    scroll: [["port", 0, 2400]],
  },
  {
    name: "a row of a plain list",
    tree: stage(
      [
        "port",
        "position: absolute; left: 50px; top: 50px; width: 300px; height: 200px; overflow: scroll; scrollbar-width: none",
        ...Array.from({ length: 12 }, (_, i): Box => [
          `row${i}`,
          `height: 40px; background: silver${i === 3 ? "; anchor-name: --a" : ""}`,
        ]),
      ],
      box(`position-anchor: --a; position-area: right; ${SIZE}`),
    ),
    watch: ["row3", "box"],
    scroll: [["port", 0, 90]],
  },
  {
    name: "a zoomed page",
    tree: [
      [
        "stage",
        "position: relative; width: 300px; height: 200px; zoom: 2",
        ["anchor", "width: 100px; height: 40px; margin: 30px; anchor-name: --a"],
        box("position-anchor: --a; position-area: bottom; margin: 5px; width: anchor-size(width); height: 30px"),
        ["other", `position: absolute; top: calc(anchor(--a bottom) + 10px); left: anchor(--a 50%); ${SIZE}`],
      ],
    ],
    watch: ["anchor", "box", "other"],
  },
  ...["none", "grayscale(1)"].map((filter): Case => ({
    name: `a fixed box in a box with filter: ${filter}`,
    tree: [
      [
        "stage",
        "width: 800px; height: 600px",
        ["anchor", "position: absolute; left: 200px; top: 200px; width: 100px; height: 40px; anchor-name: --a"],
        [
          "inner",
          `position: absolute; left: 50px; top: 70px; width: 400px; height: 300px; filter: ${filter}`,
          ["box", `position: fixed; position-anchor: --a; top: anchor(bottom); right: 10px; ${SIZE}`],
        ],
      ],
    ],
    watch: ["box"],
  })),
  one("a moved and turned box", `position-anchor: --a; position-area: bottom; transform: translate(7px, 9px); ${SIZE}`),
  ...(["flex", "grid"] as const).map((display): Case => ({
    name: `beside its button in a centred ${display}`,
    tree: stage([
      "button",
      `display: ${display}; align-items: center; justify-content: center; justify-items: center; margin: 100px; width: 120px; height: 50px; anchor-name: --a`,
      box(`left: anchor(--a right); margin-left: 6px; ${SIZE}`),
      ["over", `position: absolute; bottom: anchor(--a top); width: 200px; height: 20px`],
    ]),
    watch: ["box", "over"],
  })),
  {
    name: "a column pushed to its end",
    tree: stage([
      "column",
      "display: flex; flex-direction: column; justify-content: flex-end; align-items: end; margin: 100px; width: 120px; height: 90px; anchor-name: --a",
      box(`left: anchor(--a right); ${SIZE}`),
      ["over", "position: absolute; bottom: anchor(--a top); width: 200px; height: 20px"],
    ]),
    watch: ["box", "over"],
  },
  {
    name: "the containing block grows",
    tree: stage([
      "block",
      "position: relative; width: 50%; height: 200px",
      ["anchor", "margin-left: 60%; width: 40px; height: 40px; anchor-name: --a"],
      box("position-anchor: --a; position-area: bottom span-left; height: 10px; width: 100%"),
    ]),
    watch: ["anchor", "box"],
    change: [["block", "width: 90%; padding-top: 10px"]],
  },
  path(
    "flips when it overflows, and stays",
    "position-area: bottom; position-try-fallbacks: flip-block",
    [300, 100, 20, 400, 455, 461, 500, 455, 300, 105, 99, 90, 300],
  ),
  path("flips at once", "position-area: bottom; position-try-fallbacks: flip-block", [500, 400, 300, 90]),
  path("fits nowhere", "height: 500px; position-area: bottom; position-try-fallbacks: flip-block", [300, 400, 200, 50]),
  path(
    "most-height, all fit",
    "position-area: bottom; position-try: most-height flip-block",
    [100, 300, 400, 470, 300],
  ),
  path("most-height, more above", "position-area: bottom; position-try: most-height flip-block", [400, 100, 50]),
  path("a @position-try rule", "position-area: bottom; position-try-fallbacks: --big", [500, 300]),
  path("a rule and a tactic", "position-area: bottom; position-try-fallbacks: --right flip-inline", [500]),
  path("a rule that is not there", "position-area: bottom; position-try-fallbacks: --nope, --right", [500]),
  path("a position area to try", "position-area: bottom; position-try-fallbacks: top left", [500]),
  path(
    "insets flip",
    "top: anchor(bottom); left: anchor(left); margin-top: 7px; position-try-fallbacks: flip-block",
    [300, 455, 480, 300],
  ),
  path("over the diagonal", "position-area: bottom; position-try-fallbacks: flip-start", [500]),
  path(
    "flips without an anchor",
    "position-anchor: none; top: 550px; left: 20px; position-try-fallbacks: flip-block",
    [500],
  ),
  path(
    "slides back into its room",
    "position-area: right; position-try-fallbacks: flip-inline",
    [300, 580, 595, 500, 300],
  ),
  path("margins count", "position-area: bottom; margin-bottom: 10px; position-try-fallbacks: flip-block", [448, 452]),
  path(
    "several tactics",
    "position-area: bottom right; width: 650px; position-try-fallbacks: flip-inline, flip-block, flip-block flip-inline, top",
    [500],
  ),
  path("leaves the side it overflows", "position-area: top; position-try-fallbacks: right", [120, 90, 120, -5]),
  path(
    "a named anchor scrolls away",
    "position-anchor: none; top: anchor(--a bottom); left: 0; position-try-fallbacks: flip-block",
    [300, 400, 490, 510, 300],
  ),
  path(
    "keeps its position when its size changes",
    "position-area: bottom; position-try-fallbacks: flip-block",
    [500, 300],
    {
      change: [["box", "width: 61px"]],
    },
  ),
  path("no positions left", "position-area: bottom; position-try-fallbacks: flip-block", [500, 300], {
    change: [["box", "position-try-fallbacks: none"]],
  }),
  one("the anchor moves", `position-anchor: --a; position-area: bottom; ${SIZE}`, {
    change: [["anchor", "left: 420px; top: 260px; width: 50px"]],
  }),
  one("the anchor goes", `position-anchor: --a; position-area: bottom; left: 40px; top: 50px; ${SIZE}`, {
    change: [["anchor", "display: none"]],
  }),
  one("the name goes", `top: anchor(--a bottom, 7px); left: 0; ${SIZE}`, {
    change: [["anchor", "anchor-name: --z"]],
  }),
  one("the area changes", `position-anchor: --a; position-area: bottom; ${SIZE}`, {
    change: [["box", "position-area: top left"]],
  }),
];
