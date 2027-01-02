import { compat } from "./bcd";
import { catalogPath, nativeProperties, webkitNames, type NativeProperty } from "./native";

export type Status =
  "supported" | "partial" | "unsupported" | "planned" | "on-hold" | "not-planned" | "deprecated" | "declared";
export type Platform = "windows" | "macos" | "linux";
export type Kind =
  | "property"
  | "shorthand"
  | "selector"
  | "pseudo-class"
  | "pseudo-element"
  | "at-rule"
  | "function"
  | "media-feature"
  | "unit"
  | "feature";
export type Release =
  | "0.2.0"
  | "0.3.0"
  | "0.4.0"
  | "0.5.0"
  | "0.6.0"
  | "0.7.0"
  | "0.8.0"
  | "0.9.0"
  | "0.10.0"
  | "0.11.0"
  | "0.12.0"
  | "0.13.0"
  | "0.14.0"
  | "0.15.0"
  | "0.16.0"
  | "Unreleased";
/** The release a platform's support arrived in, for the platforms where it differs from the entry's `since`. */
export type PlatformSince = Partial<Record<Platform, Release>>;

export const categories = [
  "Stylesheets",
  "Box model and sizing",
  "Layout",
  "Spacing and logical properties",
  "Typography and text",
  "Color",
  "Backgrounds and borders",
  "Effects",
  "Transforms",
  "Transitions and animations",
  "Scrolling",
  "Interaction",
  "SVG properties in CSS",
  "Containment and hints",
  "Generated content and lists",
  "Selectors",
  "At-rules",
  "Media features",
  "Values and units",
  "Vendor prefixes",
  "Additional properties",
] as const;
export type Category = (typeof categories)[number];

/** Section prose from the coverage page that applies to the whole category. Inline code is Markdown. */
export const categoryNotes: Readonly<Partial<Record<Category, string>>> = {
  "Transitions and animations":
    "These properties animate (transitions, `@keyframes`, `element.animate()`): `opacity`, `color`, `background-color`, the `mesh-gradient()`s of `background-image` and `mask-image`, `border-color`, `text-decoration-color`, `text-shadow`, `box-shadow`, `fill`, `stroke`, `width`, `height`, `min-*`, `max-*`, `padding-*`, `margin-*`, the `border-*-radius` corners, `corner-shape` and its corners, `border-*-width`, `row-gap`, `column-gap`, `font-size`, `object-position`, `aspect-ratio`, `transform`, `filter`, `backdrop-filter` and `--shading`. Transitions and `@keyframes` also interpolate compatible typed custom properties registered with `@property` or `CSS.registerProperty()`. `overflow` animates discretely in `@keyframes` and `element.animate()`. Any other property snaps to its end value.",
  "SVG properties in CSS":
    "App stylesheets use Skathi's cascade. An inline `<svg>` also has its own renderer, which reads presentation attributes, element styles and a `<style>` inside the SVG.",
  "Media features":
    "An unknown feature produces an advisory. It stays unknown under `not`. A true alternative joined with `or` can still match.",
  "Vendor prefixes":
    "Write unprefixed properties. Skathi reads a set of `-webkit-` spellings as the unprefixed property, which then has that property's status. Every other vendor-prefixed property is dropped without an advisory, as Chromium drops what it does not know.",
};

export interface ValueSupport {
  defaultOnly?: boolean;
  value: string;
  status: Status;
  note?: string;
  /** Only when it differs from the entry's `since`. */
  since?: Release;
}

export interface CssEntry {
  source?: string;
  slug: string;
  name: string;
  kind: Kind;
  category: Category;
  summary: string;
  status: Status;
  platforms: Record<Platform, Status>;
  since?: Release;
  platformSince?: PlatformSince;
  experimental?: boolean;
  /** Deprecated on the web (BCD), as opposed to `status: "deprecated"` in Skathi. */
  webDeprecated?: boolean;
  skathiOnly?: boolean;
  mdn?: string;
  values?: ValueSupport[];
  /** What works and how it behaves. */
  notes?: string[];
  /** What differs from browsers. */
  limitations?: string[];
  /** What to write instead. */
  workaround?: string;
  /** Interpolated by transitions, `@keyframes` and `element.animate()`; anything else snaps. */
  animates?: "interpolated" | "discrete";
  related?: string[];
  aliases?: string[];
}

type Extra = Partial<
  Pick<
    CssEntry,
    | "values"
    | "notes"
    | "limitations"
    | "workaround"
    | "animates"
    | "related"
    | "aliases"
    | "skathiOnly"
    | "experimental"
    | "since"
    | "platformSince"
    | "platforms"
  >
> & { slug?: string };

interface Draft extends Extra {
  name: string;
  kind: Kind;
  status: Status;
  summary: string;
}

const OK = "supported";
const PART = "partial";
const PLAN = "planned";
const NO = "not-planned";

const FIRST_RELEASE: Release = "0.2.0";

const draft =
  (kind: Kind) =>
  (name: string, status: Status, summary: string, x: Extra = {}): Draft => ({ name, kind, status, summary, ...x });
const prop = draft("property");
const sh = draft("shorthand");
function declarationStatus(property: NativeProperty): Status {
  return property.status === "supported" || property.status === "partial" ? property.status : "unsupported";
}
const declaration =
  (kind: "property" | "shorthand") =>
  (name: string, summary: string, extra?: Extra): Draft => {
    const property = nativeProperties.get(name);
    if (!property) throw new Error(`The CSS reference describes ${name}, but it is missing from ${catalogPath}`);
    return draft(kind)(name, declarationStatus(property), summary, extra);
  };
const nativeProp = declaration("property");
const nativeSh = declaration("shorthand");
const pc = draft("pseudo-class");
const pe = draft("pseudo-element");
const at = draft("at-rule");
const fn = draft("function");
const mf = draft("media-feature");
const unit = draft("unit");
const named =
  (kind: Kind) =>
  (slug: string, name: string, status: Status, summary: string, x: Extra = {}): Draft => ({
    slug,
    name,
    kind,
    status,
    summary,
    ...x,
  });
const kw = named("feature");
const feat = named("feature");
const sel = named("selector");

function v(value: string, status: Status, note?: string, since?: Release): ValueSupport {
  return { value, status, ...(note === undefined ? {} : { note }), ...(since === undefined ? {} : { since }) };
}

function slugFor(d: Draft): string {
  if (d.slug !== undefined) return d.slug;
  const bare = d.name
    .replace(/^[:@-]+/, "")
    .replace(/\(\)$/, "")
    .toLowerCase();
  switch (d.kind) {
    case "property":
    case "shorthand":
      return bare;
    case "at-rule":
      return `at-${bare}`;
    case "pseudo-class":
    case "pseudo-element":
      return `pseudo-${bare}`;
    case "function":
      return `function-${bare}`;
    case "media-feature":
      return `media-${bare}`;
    case "unit":
      return `unit-${bare}`;
    default:
      throw new Error(`${d.name}: a ${d.kind} entry needs an explicit slug`);
  }
}

function section(category: Category, drafts: readonly Draft[], fromCatalog = false): CssEntry[] {
  return drafts.map((d) => {
    const slug = slugFor(d);
    const native = (d.kind === "property" || d.kind === "shorthand") && nativeProperties.get(d.name);
    const nativeStatus = native && declarationStatus(native);
    const available =
      (nativeStatus === OK || nativeStatus === PART) && (d.status === PLAN || d.status === "on-hold")
        ? nativeStatus
        : d.status;
    const limited = (native && native.status === PART) || d.values?.some((value) => value.status !== OK);
    const status = available === OK && limited ? PART : available;
    const e: CssEntry = {
      ...d,
      slug,
      name: d.kind === "media-feature" ? `@media (${d.name})` : d.name,
      category,
      status,
      platforms: d.platforms ?? { windows: status, macos: status, linux: status },
    };
    if ((d.status === OK || d.status === PART) && !fromCatalog) e.since = d.since ?? FIRST_RELEASE;
    if (fromCatalog) e.source = catalogPath;
    if (native) {
      const values = new Map((d.values ?? []).map((v) => [v.value, v]));
      for (const value of native.applied) {
        if (values.has(value)) continue;
        const functionName = /^([-a-z]+)\(/.exec(value)?.[1];
        const since = functionName ? values.get(`${functionName}()`)?.since : undefined;
        values.set(
          value,
          native.status === "ignored"
            ? v(value, "unsupported", "Accepted by the parser without a visible effect.")
            : v(value, OK, undefined, since),
        );
      }
      for (const value of native.refused) {
        if (!values.has(value)) values.set(value, v(value, "unsupported", "Not applied by the app stylesheet mapper."));
      }
      e.values = [...values.values()];
      if (native.note) {
        const note = /[.!?]$/.test(native.note) ? native.note : `${native.note}.`;
        e.notes = [...new Set([...(e.notes ?? []), note])];
      }
      if (native.webkit) e.aliases = [...new Set([...(e.aliases ?? []), `-webkit-${native.name}`])];
    }
    const info = compat(e);
    if (info?.mdn !== undefined) e.mdn = info.mdn;
    if (info?.experimental) e.experimental = true;
    if (info?.deprecated) e.webDeprecated = true;
    return e;
  });
}

const SIZE_NOTE =
  "Lengths, percentages, `auto`, `none` and `calc()` are supported. Use `min-content`, `max-content` or `fit-content` to size the box from its contents.";
const SIZING_VALUES = [
  v("min-content", OK),
  v("max-content", OK),
  v("fit-content", OK),
  v(
    "calc-size()",
    OK,
    "Sizes the box from its `auto`, `min-content`, `max-content`, `fit-content` or `content` size; see `calc-size()`.",
    "0.4.0",
  ),
];
const SIZING = ["width", "height", "min-width", "min-height", "max-width", "max-height"];
const LOGICAL_SIZING = [
  "inline-size",
  "block-size",
  "min-inline-size",
  "max-inline-size",
  "min-block-size",
  "max-block-size",
];
const FLOW_RELATIVE = "Mapped left-to-right, top-to-bottom.";
const MASK_LIMITS = [
  "SVG and raster `url()` images and gradients work.",
  "`url(#id)` references are not applied.",
  "A `position: fixed` descendant is not masked.",
];
const MASKS = [
  "mask",
  "mask-image",
  "mask-position",
  "mask-repeat",
  "mask-size",
  "mask-mode",
  "mask-clip",
  "mask-origin",
  "mask-composite",
];
const GRADIENT_NOTE = "Color hints and two-position color stops are supported.";
const GRADIENT_SPACE =
  "Choose `in srgb`, `srgb-linear`, `lab`, `oklab`, `lch`, `oklch`, `hsl` or `hwb`. Polar spaces take `shorter hue`, `longer hue`, `increasing hue` or `decreasing hue`.";
const GRADIENTS = [
  "function-linear-gradient",
  "function-radial-gradient",
  "function-conic-gradient",
  "function-repeating-linear-gradient",
  "function-repeating-radial-gradient",
  "function-repeating-conic-gradient",
  "function-mesh-gradient",
];
const COLOR_FUNCTIONS = [
  "function-rgb",
  "function-hsl",
  "function-hwb",
  "function-lab",
  "function-lch",
  "function-oklab",
  "function-oklch",
  "function-color",
  "function-color-mix",
];
const OUTLINES = ["outline", "outline-width", "outline-color", "outline-style", "outline-offset"];
const TRANSITIONS = [
  "transition",
  "transition-property",
  "transition-duration",
  "transition-timing-function",
  "transition-delay",
  "transition-behavior",
];
const ANIMATIONS = [
  "animation",
  "animation-name",
  "animation-duration",
  "animation-timing-function",
  "animation-delay",
  "animation-iteration-count",
  "animation-direction",
  "animation-fill-mode",
  "animation-play-state",
];
const SVG_FILTER =
  "Works on a shape inside SVG through its own style or filter attribute. For an app box, use `--shading`.";
const STATE_LIMIT = "User-action states inside `:has()` are unsupported.";
const STATES = ["pseudo-hover", "pseudo-active", "pseudo-focus", "pseudo-focus-visible", "pseudo-focus-within"];
const SHADOW_DOM_LIMIT = "There is no shadow DOM, so it matches nothing.";
const SVG_STYLE_ONLY =
  "The SVG renderer reads this property from the element's inline style or a stylesheet inside the SVG. An app stylesheet cannot set it.";
const CONST_MATH = "Supported with constant arguments.";
const MEDIA_SIZE_LIMIT = "Use absolute lengths, `em` or `rem`. Media queries use the initial 16px font size.";
const VIEWPORT_NOTE =
  "The window is the viewport, so the small (`s`), large (`l`) and dynamic (`d`) variants are equal.";
const GAP_NORMAL_LIMIT = "`normal` changes nothing, so it cannot undo an earlier gap; write `0`.";
const SVG_STATE_LIMIT =
  "Not applied from a `:hover`, `:focus`, `:active` or ancestor-state rule, with an advisory; toggle a class instead.";
const ROOT_HALF_EM = (unit: string) =>
  `Not measured from the root element's font: \`1${unit}\` is always half of \`1rem\`.`;
const ABSOLUTE_UNIT = {
  notes: [
    "Viewport size queries accept physical lengths. Container size queries accept them from 0.4. A constant expression such as `calc(1in + 1px)` also resolves to pixels.",
  ],
  limitations: ["A bare physical length in a declaration such as `width: 1in` leaves the previous width in effect."],
  workaround: "Use CSS pixels for a size declaration. One CSS inch equals 96 CSS pixels.",
  related: ["unit-px", "media-width", "at-container", "function-calc"],
} satisfies Extra;

const stylesheets = section("Stylesheets", [
  feat(
    "feature-style-blocks",
    "`<style>` blocks and global stylesheets",
    OK,
    "Styles written in a `<style>` block of a Vue single-file component or a Svelte component, or in a global `.css` file.",
    {
      aliases: ["<style>", "global css", "vue sfc style", "svelte style"],
      related: ["feature-scoped-styles"],
    },
  ),
  feat(
    "feature-scoped-styles",
    "Scoped styles (`<style scoped>`)",
    OK,
    "Styles that apply only to the component that declares them: `<style scoped>` in Vue, component styles in Svelte.",
    {
      notes: ["`:deep()`, `:slotted()` and `:global()` work as the framework compiles them."],
      aliases: ["<style scoped>", ":deep()", ":slotted()", ":global()", "component-scoped styles"],
      related: ["feature-style-blocks", "at-scope"],
    },
  ),
  feat(
    "feature-v-bind-in-css",
    "`v-bind()` in `<style>`",
    OK,
    "Binds a CSS value in a Vue `<style>` block to component state.",
    {
      aliases: ["v-bind", "vue css variables"],
    },
  ),
  feat(
    "feature-inline-style",
    "Inline styles and `element.style`",
    OK,
    "Declarations in an element's `style` attribute or set from script through `element.style`.",
    {
      aliases: ["style attribute", "element.style", "inline style"],
    },
  ),
  feat(
    "feature-cascade",
    "Cascade: `!important`, specificity, source order",
    OK,
    "The rules that decide which declaration wins when several apply to the same element.",
    {
      aliases: ["!important", "specificity", "source order", "cascade"],
    },
  ),
  feat(
    "feature-css-nesting",
    "CSS nesting",
    OK,
    "Nest selectors with & or an implicit descendant. Nested @media, @supports, @container and @layer blocks keep the parent selector. Declarations after a nested rule retain their source order.",
    {
      aliases: ["nesting", "&", "nesting selector"],
    },
  ),
  feat(
    "feature-css-modules",
    "CSS modules (`<style module>`)",
    PLAN,
    "Exposes a Vue component's class names as locally scoped, generated names through `$style` or `useCssModule()`.",
    {
      limitations: ["`useCssModule()` returns `{}`."],
      aliases: ["<style module>", "useCssModule", "css modules", "$style"],
    },
  ),
  feat(
    "feature-preprocessors",
    'Preprocessors (`<style lang="scss">`, `less`, `stylus`)',
    PART,
    "Style languages that compile to CSS, selected with the `lang` attribute of a `<style>` block.",
    {
      since: "0.7.0",
      notes: ["Packaged Vue apps with a root Vite config use the app's installed style preprocessor."],
      limitations: ["The native hot-reload builder and projects without a Vite config read the block as plain CSS."],
      workaround: "Import precompiled CSS when sharing styles with the hot-reload builder.",
      aliases: ["scss", "sass", "less", "stylus", 'lang="scss"'],
    },
  ),
  feat(
    "feature-tailwind-3",
    "Tailwind CSS 3.4",
    OK,
    "A utility-first CSS framework that generates the classes an app uses from a `tailwind.config.*` file.",
    {
      notes: [
        "`sk dev` and `sk build` run it when the app has a `tailwind.config.*` file, with the app's own `tailwindcss` 3: `bun add -d tailwindcss@3`.",
      ],
      aliases: ["tailwind", "tailwindcss"],
      related: ["feature-tailwind-4"],
    },
  ),
  feat(
    "feature-tailwind-4",
    "Tailwind CSS 4",
    PART,
    "The CSS-first version of the Tailwind utility framework, configured from the stylesheet.",
    {
      notes: [
        'Run `bun add -d tailwindcss @tailwindcss/postcss` and add `@import "tailwindcss";` to the app stylesheet. An app using the Tailwind Vite or CLI integration already has the compiler.',
        "Use `@theme` for design tokens. `sk dev` scans source edits and reloads the generated utilities. A Vite build uses the app's own plugin.",
      ],
      limitations: [
        "On the element itself, `blur-*`, `drop-shadow-*`, `brightness-*` and `grayscale` work. Backdrop filters support blur, brightness, grayscale and saturation.",
        "Float and clear, multi-column layout, tables, resize handles, blend modes, the `rtl:` variant and 3D transforms do not work on native elements.",
      ],
      aliases: ["tailwind", "tailwindcss", "tailwind v4"],
      related: ["feature-tailwind-3", "at-layer", "at-property"],
    },
  ),
]);

const boxModel = section("Box model and sizing", [
  nativeProp("width", "Sets the width of an element's box.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: SIZING.filter((s) => s !== "width"),
  }),
  nativeProp("height", "Sets the height of an element's box.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: SIZING.filter((s) => s !== "height"),
  }),
  nativeProp("min-width", "Sets the smallest width an element's box can shrink to.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: ["width", "max-width"],
  }),
  nativeProp("min-height", "Sets the smallest height an element's box can shrink to.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: ["height", "max-height"],
  }),
  nativeProp("max-width", "Sets the largest width an element's box can grow to.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: ["width", "min-width"],
  }),
  nativeProp("max-height", "Sets the largest height an element's box can grow to.", {
    notes: [SIZE_NOTE],
    values: SIZING_VALUES,
    animates: "interpolated",
    related: ["height", "min-height"],
  }),
  nativeProp("box-sizing", "Sets whether an element's declared width and height include its padding and border.", {
    notes: ["With `content-box`, padding and borders add to the declared dimensions."],
    values: [v("border-box", OK), v("content-box", OK)],
  }),
  nativeProp("aspect-ratio", "Sets a preferred width-to-height ratio for an element's box.", {
    values: [
      v("<ratio>", OK, "A number or a pair such as `16 / 9` sets the preferred ratio when a dimension is automatic."),
      v("auto", OK, "Undoes an earlier ratio; a replaced element keeps its natural ratio.", "0.4.0"),
      v(
        "auto <ratio>",
        OK,
        "`<img>`, `<video>`, `<canvas>` and Lottie stickers keep their natural ratio; any other box takes the ratio.",
        "0.4.0",
      ),
    ],
    notes: [
      "A `min-*` or `max-*` size on one axis is carried through the ratio to the other, as in browsers.",
      "An `<img>` with a relative width, such as `width: 100%`, takes its height from the ratio.",
    ],
    animates: "interpolated",
    related: ["width", "height", "at-container", "media-aspect-ratio"],
  }),
  ...LOGICAL_SIZING.map((name) =>
    prop(
      name,
      OK,
      `The flow-relative counterpart of \`${name.replace("inline-size", "width").replace("block-size", "height")}\`: sets the box's size along the ${name.includes("inline") ? "inline" : "block"} axis.`,
      {
        since: "0.4.0",
        notes: [`${FLOW_RELATIVE} ${SIZE_NOTE}`],
        values: SIZING_VALUES.map(({ since: _, ...value }) => value),
        related: LOGICAL_SIZING.filter((s) => s !== name),
      },
    ),
  ),
  nativeSh(
    "overflow",
    "Sets what happens to content that does not fit in an element's box: shown, clipped, or scrolled.",
    {
      notes: [
        "Values: `visible`, `hidden`, `clip`, `auto`, `scroll`.",
        "Animates discretely in `@keyframes` and `element.animate()`.",
      ],
      values: [v("auto", OK, "Overlay scrollbars."), v("scroll", OK, "Overlay scrollbars.")],
      animates: "discrete",
      related: ["overflow-x", "overflow-y", "scrollbar-width", "scrollbar-color"],
    },
  ),
  nativeProp("overflow-x", "Sets what happens to content that overflows an element's left and right edges.", {
    notes: ["Values: `visible`, `hidden`, `clip`, `auto`, `scroll`."],
    related: ["overflow", "overflow-y"],
  }),
  nativeProp("overflow-y", "Sets what happens to content that overflows an element's top and bottom edges.", {
    notes: ["Values: `visible`, `hidden`, `clip`, `auto`, `scroll`."],
    related: ["overflow", "overflow-x"],
  }),
  prop(
    "overflow-clip-margin",
    NO,
    "Sets how far outside its box an element with `overflow: clip` may paint before it is clipped.",
    { related: ["overflow"] },
  ),
  nativeProp("visibility", "Shows or hides an element without changing the layout.", {
    limitations: [
      "`collapse` behaves as `hidden`.",
      "A child with `visibility: visible` inside a `visibility: hidden` box stays hidden and takes no pointer events.",
    ],
  }),
]);

const layout = section("Layout", [
  nativeProp("display", "Sets the kind of box an element generates and how its children are laid out.", {
    values: [
      v("block", OK),
      v("flex", OK),
      v("grid", OK),
      v("grid-lanes", OK, "Experimental. Each item stacks in the shortest available lane.", "0.14.0"),
      v("inline-grid-lanes", OK, "Experimental.", "0.14.0"),
      v("block grid-lanes", OK, "Equivalent to grid-lanes.", "0.14.0"),
      v("inline grid-lanes", OK, "Equivalent to inline-grid-lanes.", "0.14.0"),
      v("none", OK),
      v(
        "flow-root",
        PART,
        "Lays out as `block`, so a child's margins still collapse through it; add `padding` or `overflow: hidden`.",
      ),
      v("inline", OK),
      v("inline-block", OK),
      v("inline-flex", OK),
      v("inline-grid", OK),
      v("list-item", PART, "Laid out as a block; markers are drawn on `<li>` only."),
      v("contents", NO, "Laid out as `block` without an advisory."),
      v("table and the other table values", NO, "Laid out as blocks; build tables with grid or flex rows."),
    ],
    notes: [
      "Text and inline-level boxes between two blocks share lines: they wrap together at every break opportunity, whichever elements the words are in. The background, border and padding of an inline element continue from line to line, see `box-decoration-break`.",
      "A block inside an inline element stands on its own between the lines above and under it, as wide as the container. The inline element's background, border and padding are painted around those lines, not behind the block.",
      "`<img>`, `<svg>`, `<canvas>`, `<video>` and `<iframe>` are inline until `display` says otherwise, as in a browser. In a block, they stand on the baseline of a line, beside what is around them, which leaves a gap of a few pixels below one, for the descenders of its line; `display: block` removes it. A flex or grid item and an absolutely positioned box is a block, without the gap.",
      "`<lottie>`, `<sk-layer>` and `<sk-surface>` are blocks. Give one `display: inline-block` to set it in a line of text.",
    ],
    aliases: [
      "display: grid-lanes",
      "display: inline-grid-lanes",
      "display: inline",
      "display: contents",
      "display: table",
      "display: list-item",
      "inline-block",
      "flow-root",
    ],
  }),
  nativeSh("flex", "Sets how a flex item grows, shrinks and what size it starts from, in one declaration.", {
    limitations: ["`flex-basis: content` and `flex-basis: min-content` are not supported."],
    related: ["flex-grow", "flex-shrink", "flex-basis"],
  }),
  nativeProp("flex-grow", "Sets how much of the free space in a flex container an item takes.", {
    related: ["flex", "flex-shrink", "flex-basis"],
  }),
  nativeProp("flex-shrink", "Sets how much a flex item shrinks when the container is too small.", {
    related: ["flex", "flex-grow", "flex-basis"],
  }),
  nativeProp("flex-basis", "Sets the starting size of a flex item before free space is distributed.", {
    values: [
      v("content", NO),
      v("min-content", NO),
      v("calc-size()", OK, "Starts from the item's measured size, such as `calc-size(content, size * 2)`.", "0.4.0"),
    ],
    related: ["flex", "flex-grow", "flex-shrink"],
  }),
  nativeProp("flex-direction", "Sets the direction flex items are placed in: row or column, normal or reversed.", {
    related: ["flex-wrap", "flex-flow"],
  }),
  nativeProp("flex-wrap", "Sets whether flex items wrap onto several lines.", {
    related: ["flex-direction", "flex-flow"],
  }),
  nativeSh("flex-flow", "Sets `flex-direction` and `flex-wrap` in one declaration.", {
    since: "0.4.0",
    notes: ["A half left out resets to its initial value: `flex-flow: wrap` is `row wrap`."],
    related: ["flex-direction", "flex-wrap"],
  }),
  nativeProp("order", "Sets the order an item is laid out in within a flex or grid container.", {
    notes: ["Works in flex and grid containers."],
  }),
  nativeProp(
    "align-items",
    "Sets the default alignment of the items of a flex or grid container on the cross or block axis.",
    {
      values: [v("normal", NO, "Prints an advisory; `stretch` is already the default.")],
      related: ["align-self", "align-content", "place-items"],
    },
  ),
  nativeProp("align-self", "Overrides `align-items` for one flex or grid item.", {
    values: [v("auto", OK, "Uses the alignment set by the parent."), v("normal", OK)],
    related: ["align-items", "place-self"],
  }),
  nativeProp(
    "align-content",
    "Distributes the lines of a flex container or the tracks of a grid along the cross or block axis.",
    {
      values: [v("normal", OK), v("baseline values", PART, "Uses start alignment.")],
      related: ["align-items", "place-content"],
    },
  ),
  nativeProp("justify-content", "Distributes flex items or grid tracks along the main or inline axis.", {
    values: [v("left", NO), v("right", NO), v("normal", OK)],
    related: ["justify-items", "justify-self", "place-content"],
  }),
  nativeProp("justify-items", "Sets the default inline-axis alignment of the items of a grid container.", {
    related: ["justify-self", "place-items"],
  }),
  nativeProp("justify-self", "Overrides `justify-items` for one grid item.", {
    limitations: ["`auto` and `normal` compute to `stretch` instead of taking the container's `justify-items`."],
    related: ["justify-items", "place-self"],
  }),
  nativeSh("place-items", "Sets `align-items` and `justify-items` in one declaration.", {
    related: ["align-items", "justify-items"],
  }),
  nativeSh("place-content", "Sets `align-content` and `justify-content` in one declaration.", {
    related: ["align-content", "justify-content"],
  }),
  nativeSh("place-self", "Sets `align-self` and `justify-self` in one declaration.", {
    related: ["align-self", "justify-self"],
  }),
  nativeSh("gap", "Sets the gaps between rows and columns in flex and grid layouts.", {
    limitations: [GAP_NORMAL_LIMIT],
    related: ["row-gap", "column-gap"],
    aliases: ["grid-gap"],
  }),
  nativeProp("row-gap", "Sets the gap between rows in flex and grid layouts.", {
    limitations: [GAP_NORMAL_LIMIT],
    animates: "interpolated",
    related: ["gap", "column-gap"],
    aliases: ["grid-row-gap"],
  }),
  nativeProp("column-gap", "Sets the gap between columns in flex and grid layouts.", {
    limitations: [GAP_NORMAL_LIMIT],
    animates: "interpolated",
    related: ["gap", "row-gap"],
    aliases: ["grid-column-gap"],
  }),
  ...(["columns", "rows"] as const).map((axis) =>
    prop(`grid-template-${axis}`, PART, `Defines the sizes of a grid's ${axis}.`, {
      notes: [
        "Lengths, `%`, `fr`, `auto`, `min-content`, `max-content`, `minmax()` and `repeat()` including `auto-fill` / `auto-fit` are supported.",
        "For grid lanes, `auto-fill` and `auto-fit` can repeat intrinsic tracks. Give each track outside the repetition a fixed minimum or maximum.",
      ],
      values: [
        v("none", OK, "Clears the explicit tracks."),
        v("repeat(auto-fill, max-content)", OK, "An intrinsic size can set the number of repeated lanes.", "0.14.0"),
        v("fit-content()", NO),
        v("named lines", PART, "Track sizes are applied. The line names are ignored, so place items by line number."),
        v("subgrid", NO),
        v("masonry", NO),
      ],
      related: [
        axis === "columns" ? "grid-template-rows" : "grid-template-columns",
        "grid-template",
        "grid-auto-" + axis,
      ],
      aliases: ["fit-content()", "minmax()", "repeat()", "fr", "subgrid", "masonry"],
    }),
  ),
  nativeProp("grid-lanes-direction", "Chooses the track axis of a grid lanes container.", {
    since: "0.14.0",
    experimental: true,
    notes: ["CSS Grid Level 3 is still in draft. The property name and values may change."],
    values: [
      v("normal", OK, "Uses rows if only a row template is set. Otherwise it uses columns."),
      v("column", OK, "Stack cards vertically in columns."),
      v("row", OK, "Stack cards horizontally in rows."),
    ],
    related: ["display", "grid-template-columns", "grid-template-rows", "fit-tolerance"],
  }),
  nativeProp("fit-tolerance", "Sets how close a lane must be to the shortest lane to count as a tie.", {
    since: "0.14.0",
    experimental: true,
    values: [
      v("normal", OK, "Allow a difference of up to 1em."),
      v("infinite", OK, "Place items in turn regardless of lane length."),
      v(
        "<length-percentage>",
        OK,
        "Use a nonnegative value. Percentages use the content box width for columns and height for rows.",
      ),
    ],
    notes: ["Use `0` to always choose a shortest lane. A tie lets placement continue in order."],
    related: ["display", "grid-lanes-direction", "grid-auto-flow"],
  }),
  nativeSh("grid-column", "Places a grid item between column lines.", {
    notes: ["Line numbers and `span` are supported."],
    values: [v("named lines and areas", NO, "Place items by line number.")],
    related: ["grid-row", "grid-area"],
    aliases: ["grid-column-start", "grid-column-end"],
  }),
  nativeSh("grid-row", "Places a grid item between row lines.", {
    notes: ["Line numbers and `span` are supported."],
    values: [v("named lines and areas", NO, "Place items by line number.")],
    related: ["grid-column", "grid-area"],
    aliases: ["grid-row-start", "grid-row-end"],
  }),
  nativeSh("grid-area", "Places a grid item by its row and column lines, or by a named area.", {
    notes: ["Line numbers and `span` are supported."],
    values: [v("named areas", NO, "Place items by line number.")],
    related: ["grid-column", "grid-row", "grid-template-areas"],
  }),
  prop("grid-template-areas", NO, "Names areas of a grid with an ASCII-art template that items can be placed into.", {
    workaround: "Place items by line number.",
    related: ["grid-area"],
  }),
  sh("grid", NO, "Sets every explicit and implicit grid property in one declaration.", {
    workaround: "Use the longhands.",
    related: ["grid-template", "grid-template-columns", "grid-template-rows", "grid-auto-flow"],
  }),
  sh(
    "grid-template",
    NO,
    "Sets `grid-template-rows`, `grid-template-columns` and `grid-template-areas` in one declaration.",
    {
      workaround: "Use the longhands.",
      related: ["grid", "grid-template-columns", "grid-template-rows", "grid-template-areas"],
    },
  ),
  nativeProp(
    "grid-auto-flow",
    "Sets how grid items without an explicit position are placed, including the `dense` packing.",
    { notes: ["`dense` is supported."], related: ["grid-auto-rows", "grid-auto-columns"] },
  ),
  nativeProp("grid-auto-rows", "Sets the size of grid rows that are created implicitly.", {
    related: ["grid-auto-columns", "grid-auto-flow"],
  }),
  nativeProp("grid-auto-columns", "Sets the size of grid columns that are created implicitly.", {
    related: ["grid-auto-rows", "grid-auto-flow"],
  }),
  nativeProp("position", "Sets how an element is positioned: in the flow, offset, or taken out of the flow.", {
    values: [
      v("static", OK, "`top`, `right`, `bottom` and `left` do not move the box."),
      v("relative", OK, "With `z-index: auto` or `0`, the box paints above in-flow siblings."),
      v("absolute", OK),
      v("fixed", OK, "Placed against the window, and stays there whatever scrolls around it."),
      v(
        "sticky",
        OK,
        "Held at `top`, `right`, `bottom` and `left` from the nearest scroll container's edges, without leaving its parent.",
        "0.3.0",
      ),
    ],
    notes: [
      "A `fixed` box is not clipped by the `overflow` of its ancestors. As in browsers, an ancestor with a `transform`, `filter`, `backdrop-filter`, `will-change: transform` or `contain: layout` or `paint` contains the box instead of the window: the box is placed in that ancestor, scrolls with it and is clipped by it.",
      "A `sticky` box's offset is applied when the frame is painted, from that frame's scroll position: no scroll listener or re-render is involved.",
      "`getBoundingClientRect()`, `offsetTop`, `elementFromPoint()` and `IntersectionObserver` see a stuck box where it is painted.",
      "As in browsers, an ancestor with `overflow: hidden` is a scroll container, so a `sticky` box inside it sticks to that ancestor. Use `overflow: clip` to clip without becoming the reference.",
    ],
    limitations: [
      "The app's root element stands for the window: a `transform` or `filter` on it does not contain `fixed` boxes. Nor does a `transform` that only a running animation or transition sets.",
      "Under an ancestor with a `transform` that sits between a `sticky` box and its scroll container, the box is held against the untransformed edges.",
    ],
    related: ["top", "right", "bottom", "left", "inset", "z-index"],
    aliases: ["position: fixed", "position: sticky", "position: absolute"],
  }),
  nativeProp("top", "Sets the offset of a positioned element from the top.", {
    notes: ["Including `calc()` with a percentage."],
    related: ["inset", "bottom", "position"],
  }),
  nativeProp("right", "Sets the offset of a positioned element from the right.", {
    notes: ["Including `calc()` with a percentage."],
    related: ["inset", "left", "position"],
  }),
  nativeProp("bottom", "Sets the offset of a positioned element from the bottom.", {
    notes: ["Including `calc()` with a percentage."],
    related: ["inset", "top", "position"],
  }),
  nativeProp("left", "Sets the offset of a positioned element from the left.", {
    notes: ["Including `calc()` with a percentage."],
    related: ["inset", "right", "position"],
  }),
  nativeSh("inset", "Sets `top`, `right`, `bottom` and `left` in one declaration.", {
    notes: ["Including `calc()` with a percentage."],
    related: ["top", "right", "bottom", "left", "inset-inline", "inset-block"],
  }),
  nativeProp("z-index", "Sets the stacking order of positioned elements and flex or grid items.", {
    related: ["position"],
  }),
  prop("float", NO, "Takes an element out of the flow and lets text and inline content wrap around it.", {
    workaround: "Use flex or grid.",
    related: ["clear"],
  }),
  prop("clear", NO, "Moves an element below the floats that precede it.", {
    workaround: "Use flex or grid.",
    related: ["float"],
  }),
  sh("columns", NO, "Sets the number and width of the columns of a multi-column layout.", {
    workaround: "Use grid.",
    related: ["column-count", "column-width", "column-rule"],
    aliases: ["multi-column"],
  }),
  prop("column-count", NO, "Sets the number of columns of a multi-column layout.", {
    workaround: "Use grid.",
    related: ["columns"],
  }),
  prop("column-width", NO, "Sets the ideal column width of a multi-column layout.", {
    workaround: "Use grid.",
    related: ["columns"],
  }),
  sh("column-rule", NO, "Draws a line between the columns of a multi-column layout.", {
    workaround: "Use grid.",
    related: ["columns"],
    aliases: ["column-rule-width", "column-rule-style", "column-rule-color"],
  }),
  prop("break-before", NO, "Sets whether a page, column or region break happens before an element.", {
    related: ["break-after", "break-inside"],
    aliases: ["page-break-before"],
  }),
  prop("break-after", NO, "Sets whether a page, column or region break happens after an element.", {
    related: ["break-before", "break-inside"],
    aliases: ["page-break-after"],
  }),
  prop("break-inside", NO, "Sets whether a page, column or region break may happen inside an element.", {
    related: ["break-before", "break-after"],
    aliases: ["page-break-inside"],
  }),
  prop("border-collapse", NO, "Sets whether the borders of table cells are shared or separate.", {
    related: ["border-spacing", "table-layout"],
  }),
  prop("border-spacing", NO, "Sets the distance between the borders of adjacent table cells.", {
    related: ["border-collapse", "table-layout"],
  }),
  prop("table-layout", NO, "Sets the algorithm used to size a table's cells, rows and columns.", {
    related: ["border-collapse", "border-spacing"],
  }),
  nativeProp("anchor-name", "Names an element as an anchor that other positioned elements can be placed against.", {
    since: "0.15.0",
    notes: [
      "When several elements have the name, a box takes its nearest ancestor with it, or else the last one in the document.",
    ],
    limitations: ["A `::before` or `::after` cannot be an anchor."],
    related: ["position-anchor", "anchor-scope", "position-area", "function-anchor"],
    aliases: ["anchor positioning"],
  }),
  nativeProp("anchor-scope", "Keeps anchor names from being seen outside an element, or found outside it.", {
    since: "0.15.0",
    notes: ["Set it on the root of a component that is on the page more than once."],
    related: ["anchor-name", "position-anchor"],
    aliases: ["anchor positioning"],
  }),
  nativeProp("position-anchor", "Sets the default anchor element of a positioned element.", {
    since: "0.15.0",
    values: [
      v("normal", OK, "The implicit anchor when `position-area` is set, or none."),
      v("auto", OK, "The implicit anchor: for `::before` and `::after`, the element they belong to."),
      v("match-parent", OK, "The default anchor of the parent."),
    ],
    notes: [
      "The box follows its default anchor through scrolling, in the same frame. An anchor it only names in `anchor()` moves it when the layout changes, not when a scroll container between them scrolls.",
    ],
    related: ["anchor-name", "position-area", "position-visibility", "function-anchor"],
    aliases: ["anchor positioning"],
  }),
  nativeProp("position-area", "Places a positioned element in a cell or a span of cells around its default anchor.", {
    since: "0.15.0",
    notes: [
      "The cells are the containing block of the box: `max-height: 100%` is the height of the area, and the insets, `auto` margins and self-alignment work inside it.",
      "The box sits at the edge nearest the anchor, and centers on it across the other axis. `align-self` and `justify-self` change that.",
      "A box too large for its area slides towards the inside of the containing block. `safe` and `unsafe` in the self-alignment change that.",
      "Logical keywords are " + FLOW_RELATIVE.charAt(0).toLowerCase() + FLOW_RELATIVE.slice(1),
    ],
    related: ["position-anchor", "anchor-name", "position-try-fallbacks", "align-self", "justify-self"],
    aliases: ["anchor positioning", "inset-area"],
  }),
  nativeProp("position-scale", "Has a positioned element grow and shrink with the zoom of its anchor.", {
    since: "0.16.0",
    skathiOnly: true,
    values: [
      v("none", OK, "The initial value: the element keeps its size and only moves with its anchor."),
      v(
        "anchor",
        OK,
        "The element is laid out in the units of the anchor and scaled with it: text, padding and borders grow together.",
      ),
    ],
    notes: [
      "For children of an element that the embedding program paints, whose anchors are rectangles in its picture. An anchor on another element has no zoom, and `anchor` then does what `none` does.",
      "Lengths are those at a zoom of 1. `anchor-size(width)` is the width of the anchor there, so a zoom changes no layout.",
      "The zoom is the one of the default anchor, also when a `position-try` fallback stands by an anchor in another part of the picture.",
      "The scale works like a `transform` from the top left corner. `getBoundingClientRect()`, the pointer and an input method see the element as it is drawn; `offsetWidth` does not change.",
      "Text is drawn from its scaled glyphs while the zoom changes and gets sharp once it rests.",
    ],
    related: ["position-anchor", "function-anchor-size", "position-visibility"],
    aliases: ["anchor positioning", "zoom"],
  }),
  nativeProp("position-try-fallbacks", "Lists other positions for a positioned element that does not fit in its own.", {
    since: "0.15.0",
    values: [
      v("flip-block, flip-inline, flip-start", OK, "Mirrors the box over its anchor, or over the diagonal."),
      v("flip-x, flip-y", OK, "The same as `flip-inline` and `flip-block`."),
      v("a dashed name", OK, "The position a `@position-try` rule describes, alone or with flips."),
      v("a position area", OK, "The box in another `position-area`."),
    ],
    notes: [
      "The box takes the first position in which its margin box fits, and keeps it until it no longer fits. Scrolling back and forth around an edge does not make it jump.",
      "When it fits nowhere, it stays in the position it has and slides inside its containing block.",
      "The position is chosen in the frame that draws it. `getComputedStyle()` gives the insets and `position-area` in use.",
    ],
    related: ["at-position-try", "position-try-order", "position-try", "position-area", "position-visibility"],
    aliases: ["anchor positioning", "flip-block", "flip-inline", "flip-start"],
  }),
  nativeProp("position-try-order", "Sorts the positions a positioned element tries by the room they have.", {
    since: "0.15.0",
    notes: ["The element's own position is sorted with the others."],
    related: ["position-try-fallbacks", "position-try"],
    aliases: ["anchor positioning"],
  }),
  nativeSh("position-try", "Sets `position-try-order` and `position-try-fallbacks` in one declaration.", {
    since: "0.15.0",
    related: ["position-try-order", "position-try-fallbacks", "at-position-try"],
    aliases: ["anchor positioning"],
  }),
  nativeProp("position-visibility", "Hides a positioned element whose anchor cannot be seen, or that does not fit.", {
    since: "0.15.0",
    values: [
      v("anchors-visible", OK, "The default: hidden while its default anchor is scrolled or clipped out of view."),
      v("anchors-valid", OK, "Hidden while it has no default anchor."),
      v("no-overflow", OK, "Hidden while it fits in none of its positions."),
      v("always", OK),
    ],
    notes: ["A hidden box takes no pointer events, and hides the boxes anchored to it."],
    related: ["position-anchor", "position-try-fallbacks", "visibility"],
    aliases: ["anchor positioning"],
  }),
  fn(
    "anchor()",
    OK,
    "Returns a position on an anchor element's edges, for the inset properties of a positioned element.",
    {
      since: "0.15.0",
      values: [
        v("top, right, bottom, left", OK),
        v("inside, outside", OK, "The anchor's edge on the property's own side, or across from it."),
        v("start, end, self-start, self-end, center", OK),
        v("percentages", OK, "From the anchor's start edge to its end edge."),
      ],
      notes: [
        "`anchor(--name bottom)` reads a named anchor, `anchor(bottom)` the one in `position-anchor`.",
        "The second argument is used when there is no such anchor. Without it the property is `auto`, and a margin is 0.",
        "Works in `calc()` and the other math functions.",
        "Transitions of an inset that reads an anchor run when the anchor or its position changes.",
      ],
      limitations: ["Not applied in `@keyframes` and `element.animate()`."],
      related: ["anchor-name", "position-anchor", "position-area", "function-anchor-size"],
      aliases: ["anchor positioning"],
    },
  ),
]);

const spacing = section("Spacing and logical properties", [
  nativeSh("margin", "Sets the space outside an element's border, on all four sides or each side.", {
    notes: ["Negative margins and `auto` margins are supported."],
    animates: "interpolated",
    related: ["margin-inline", "margin-block", "padding"],
    aliases: ["margin-top", "margin-right", "margin-bottom", "margin-left"],
  }),
  nativeSh("padding", "Sets the space between an element's content and its border, on all four sides or each side.", {
    animates: "interpolated",
    related: ["padding-inline", "padding-block", "margin"],
    aliases: ["padding-top", "padding-right", "padding-bottom", "padding-left"],
  }),
  nativeSh("margin-inline", "Sets the margins at the start and end of the inline axis.", {
    notes: [FLOW_RELATIVE],
    related: ["margin", "margin-block"],
    aliases: ["margin-inline-start", "margin-inline-end"],
  }),
  nativeSh("margin-block", "Sets the margins at the start and end of the block axis.", {
    notes: [FLOW_RELATIVE],
    related: ["margin", "margin-inline"],
    aliases: ["margin-block-start", "margin-block-end"],
  }),
  nativeSh("padding-inline", "Sets the padding at the start and end of the inline axis.", {
    notes: [FLOW_RELATIVE],
    related: ["padding", "padding-block"],
    aliases: ["padding-inline-start", "padding-inline-end"],
  }),
  nativeSh("padding-block", "Sets the padding at the start and end of the block axis.", {
    notes: [FLOW_RELATIVE],
    related: ["padding", "padding-inline"],
    aliases: ["padding-block-start", "padding-block-end"],
  }),
  nativeSh("inset-inline", "Sets the offsets of a positioned element at the start and end of the inline axis.", {
    notes: [FLOW_RELATIVE],
    related: ["inset", "inset-block"],
    aliases: ["inset-inline-start", "inset-inline-end"],
  }),
  nativeSh("inset-block", "Sets the offsets of a positioned element at the start and end of the block axis.", {
    notes: [FLOW_RELATIVE],
    related: ["inset", "inset-inline"],
    aliases: ["inset-block-start", "inset-block-end"],
  }),
  nativeSh("border-inline", "Sets the borders at the start and end of the inline axis.", {
    notes: ["Logical sides follow horizontal left-to-right layout. The border style applies to the whole box."],
    related: ["border", "border-block"],
    aliases: [
      "border-inline-start",
      "border-inline-end",
      "border-inline-width",
      "border-inline-style",
      "border-inline-color",
      "border-inline-start-width",
      "border-inline-end-width",
      "border-inline-start-style",
      "border-inline-end-style",
      "border-inline-start-color",
      "border-inline-end-color",
    ],
  }),
  nativeSh("border-block", "Sets the borders at the start and end of the block axis.", {
    notes: ["Logical sides follow horizontal left-to-right layout. The border style applies to the whole box."],
    related: ["border", "border-inline"],
    aliases: [
      "border-block-start",
      "border-block-end",
      "border-block-width",
      "border-block-style",
      "border-block-color",
      "border-block-start-width",
      "border-block-end-width",
      "border-block-start-style",
      "border-block-end-style",
      "border-block-start-color",
      "border-block-end-color",
    ],
  }),
  ...(["start-start", "start-end", "end-start", "end-end"] as const).map((corner) =>
    nativeProp(`border-${corner}-radius`, `Rounds the ${corner} corner in horizontal left-to-right layout.`, {
      related: ["border-radius"],
    }),
  ),
]);

const typography = section("Typography and text", [
  nativeProp("font-family", "Sets a prioritized list of font families for an element's text.", {
    notes: [
      "Installed families, `@font-face` families, `serif`, `sans-serif`, `monospace` and `system-ui` are supported.",
      "Each character is drawn with the first family of the list that has a glyph for it, as in browsers, on every platform; an `@font-face` face only for the characters its `unicode-range` covers. One no family has goes to the platform's fallback, which differs by platform; one no font has is the first family's missing glyph. See [text rendering](/guides/text-rendering/#characters-the-font-lacks).",
    ],
    values: [
      v("ui-monospace", PART, "Not resolved on its own; list a fallback after it."),
      v("ui-sans-serif", PART, "Not resolved on its own; list a fallback after it."),
      v("emoji", PART, "Not resolved on its own; list a fallback after it."),
      v("other newer generic families", PART, "Not resolved on their own; list a fallback after them."),
    ],
    related: ["at-font-face", "font"],
  }),
  nativeProp("font-size", "Sets the size of an element's text.", {
    notes: ["Lengths, `%`, keywords, `smaller` / `larger` and `calc()` are supported."],
    animates: "interpolated",
    related: ["font"],
  }),
  nativeProp("font-weight", "Sets how bold an element's text is.", {
    limitations: ["`lighter` gives 100."],
    related: ["font", "font-variation-settings"],
  }),
  nativeProp("font-style", "Selects a normal, italic or oblique face of the font.", {
    notes: [
      "On a variable font, `italic` sets the `ital` axis to 1, or the `slnt` axis to -14deg when the font has no `ital` axis, and `oblique <angle>` sets `slnt` to minus the angle; both stay within the axis and the face's `@font-face` `font-style` range.",
      "A face with neither axis and no italic face of its own is drawn upright on macOS and Linux; on Windows, DirectWrite slants it.",
    ],
    related: ["font", "font-variation-settings"],
  }),
  nativeSh("font", "Sets the font's style, weight, size, line height and family in one declaration.", {
    notes: [
      "Longhands the declaration leaves out go back to their initial values, as in a browser. A `small-caps` in it is ignored, as `font-variant-caps` is.",
      "A stylesheet inside an SVG can set `font` on SVG text.",
    ],
    related: ["font-family", "font-size", "font-weight", "font-style", "line-height"],
  }),
  nativeProp("font-stretch", "Selects a condensed or expanded face of the font.", {
    notes: [
      "Keywords and percentages. A variable font draws at that `wdth`, within the axis and the face's `@font-face` `font-stretch` range; among static faces the nearest width is picked before style and weight.",
    ],
    related: ["font-width", "font-variation-settings"],
  }),
  nativeProp("font-width", "Selects a condensed or expanded face of the font; the newer name of `font-stretch`.", {
    related: ["font-stretch"],
  }),
  sh(
    "font-variant",
    PART,
    "Selects alternate glyphs such as small capitals, numeral styles and ligatures, in one declaration.",
    {
      notes: ["SVG text supports `small-caps` when the font provides small capitals.", SVG_STYLE_ONLY],
      workaround: 'In app stylesheets, use `font-feature-settings: "smcp"` where the font has it.',
      related: ["font-variant-caps", "font-variant-numeric", "font-variant-ligatures", "font-feature-settings"],
    },
  ),
  prop("font-variant-caps", NO, "Selects small-capital and other capital glyphs.", {
    workaround: 'Use `font-feature-settings: "smcp"` where the font has it.',
    related: ["font-variant", "font-feature-settings"],
  }),
  nativeProp("font-variant-numeric", "Selects numeral glyphs such as tabular, old-style or slashed-zero figures.", {
    related: ["font-variant", "font-feature-settings"],
  }),
  nativeProp("font-variant-ligatures", "Turns ligatures and contextual forms on or off.", {
    related: ["font-variant", "font-feature-settings"],
  }),
  nativeProp("font-kerning", "Turns the font's kerning on or off.", { related: ["font-feature-settings"] }),
  nativeProp("font-feature-settings", "Turns OpenType features of the font on or off by tag.", {
    aliases: ["opentype features"],
    related: ["font-variant-numeric", "font-variant-ligatures"],
  }),
  nativeProp(
    "font-variation-settings",
    "Sets the axes of a variable font by tag, such as `wdth`, `GRAD` or one of the font's own.",
    {
      values: [
        v("normal", OK, "Uses the axes `font-weight`, `font-stretch` and `font-style` set."),
        v("axis tag and value pairs", OK),
      ],
      notes: [
        "A setting overrides what `font-weight`, `font-stretch` and `font-style` set on the same axis, and a value outside the axis is clamped to it. An axis the font does not have is ignored.",
        "The `@font-face` `font-variation-settings` descriptor applies too; the property overrides it axis by axis.",
        "On macOS the axes are set on `@font-face` fonts; an installed variable font keeps the instance Core Text picks for its weight and style.",
        "`font-weight`, `font-stretch` and `font-variation-settings` are not animated: they snap to the end value.",
      ],
      related: ["font-weight", "font-style", "font-optical-sizing"],
    },
  ),
  nativeProp("font-optical-sizing", "Sets whether a variable font's optical-size axis follows the font size.", {
    limitations: ["Always `auto`."],
    related: ["font-variation-settings"],
  }),
  sh(
    "font-synthesis",
    NO,
    "Sets whether the browser may synthesize bold, italic or small-capital faces the font lacks.",
  ),
  nativeProp("font-size-adjust", "Scales fallback fonts so their x-height matches the first choice.", {
    values: [
      v("none", OK),
      v(
        "<number>",
        OK,
        "Every font of the text, the first included, is drawn at the size that makes its x-height that fraction of the font size.",
      ),
      v(
        "from-font",
        OK,
        "The number is the first available font's own, so the first font keeps its size and each fallback font is drawn at the size that matches it.",
      ),
      v("ex-height", OK, "The metric matched, and the default. A font without an x-height counts as 0.5."),
      v("cap-height", OK, "A font without a cap height counts its ascent."),
      v("ch-width", OK, 'The advance of "0"; 0.5 where the font has none.'),
      v("ic-width", OK, 'The advance of "水"; 1 where the font has none.'),
      v("ic-height", NO, "Use `ic-width`, which is the same for most CJK fonts."),
    ],
    notes: [
      "Inherited. The computed `font-size` and `em` stay as declared; `line-height: normal` is that of the font at its adjusted size, and a fallback font's taller box grows the line from there.",
      "The size is applied per run: a stretch of text the first font has no glyphs for is shaped again at its font's adjusted size.",
    ],
    limitations: [
      "`from-font` takes the first font of each element, so an element that inherits it with another `font-family` matches its own first font, not the number of the element that declared it. `getComputedStyle` returns that number for the element's own font.",
      "Text fields and `<sk-editor>` draw without it.",
    ],
    related: ["font-size", "font-family", "line-height"],
  }),
  prop(
    "font-variant-east-asian",
    NO,
    "Selects East Asian glyph variants such as simplified, traditional or ruby forms.",
  ),
  nativeProp("line-height", "Sets the height of a line of text.", {
    notes: [
      "`normal`, the initial value, comes from the first available font of the element's `font-family`: its ascent, descent and line gap, each rounded to a pixel as Chromium does. It inherits as the keyword, so each element resolves it for its own font and size.",
      "A line with glyphs from another font (a later family of the list, or the system's fallback) grows where that font's box reaches further: its rounded ascent and descent with half its rounded line gap on each side, set on the shared baseline, as Chromium unites them. Under `line-metrics: snapped` that font's snapped box. A line without such glyphs keeps the first font's height, and a declared `line-height` never grows.",
    ],
    limitations: [
      "Text fields and `<sk-editor>` keep the first font's `normal` height.",
      "Baseline alignment takes the first baseline of the text laid out on one line, so a first line that wraps before the fallback glyphs is aligned as if it held them.",
    ],
    related: ["font", "line-metrics", "line-leading", "font-size-adjust"],
  }),
  nativeProp("line-metrics", "Sets what a font contributes to the height of a line: CSS's metrics or whole pixels.", {
    skathiOnly: true,
    values: [
      v(
        "auto",
        OK,
        "As in CSS: `line-height: normal` is the font's ascent, descent and line gap, each rounded to a pixel, and the baseline is placed from the unrounded ascent and descent.",
      ),
      v(
        "snapped",
        OK,
        "The font's box is its ascent and its descent, each rounded to a whole pixel, without the line gap. Where rounding would cut into the descender, the descent is rounded up instead. The baseline is the rounded ascent below the top of the box, so it falls on a whole pixel.",
      ),
    ],
    notes: [
      "Inherited. Set it on the root to apply it across the app: `html { line-metrics: snapped }`.",
      "With `snapped`, `line-height: normal` is that box: Segoe UI at 13px is 18px tall with its baseline at 14, and the macOS system font at 13px is 16px with its baseline at 13. A `line-height` you declare keeps its meaning; the leading is then placed around the snapped box as `line-leading` says.",
      "The metrics are the font's OS/2 typographic ascent and descent when the font sets USE_TYPO_METRICS, and its `hhea` ascent and descent otherwise; the Windows ascent and descent are never used. For most fonts the three agree. Consolas is one where they do not: it is 14px tall at 13px under `snapped`, 15px under `auto`.",
      "In a line that mixes sizes, each run's box comes from its own font and size, and the line reaches as far above and below the shared baseline as its runs do.",
      "It applies to the text's layout, painting, selection and caret, `vertical-align`, `text-box-trim`, baseline alignment in flex and grid, `<input>`, `<textarea>` and `<sk-editor>`.",
      "The rules are the ones AppKit and SwiftUI use to size a label on macOS, and they are the same on every platform. Together with `line-leading: above` they put a label where a native macOS control does; see `line-leading`.",
    ],
    limitations: [
      "The descender is never clipped, for every font and size. AppKit grows the box this way only for its system font up to 21pt, so a 26px system-font label is 31px here and 30 in AppKit, and Inter at 13px is 17px here and 16 in AppKit.",
    ],
    aliases: ["integral line height", "whole-pixel line height", "native line metrics", "macOS line height"],
    related: ["line-leading", "line-height", "text-box-trim"],
  }),
  nativeProp("line-leading", "Sets where the difference between the line height and the font's box goes.", {
    skathiOnly: true,
    values: [
      v("split", OK, "As in CSS: half above the font's box and half below it."),
      v(
        "above",
        OK,
        "All of it above the box, so the baseline sits the font's descent above the bottom of the line. A line height smaller than the box takes the difference from the top.",
      ),
    ],
    notes: [
      "Inherited. Works with either `line-metrics` value.",
      "13px text with `line-height: 24px` and a 16px box: `split` puts the baseline at 17, `above` at 21.",
      "In a line that mixes sizes, each run places its own leading (its line height scaled by its size, as a unitless `line-height` does) and the line takes the most any run reaches above and below the shared baseline.",
      "macOS puts all the extra leading above the baseline when it scales a line, and controls centre the line box, not the capitals. `html { line-metrics: snapped; line-leading: above }` reproduces where AppKit and SwiftUI put a label: a 13px label is 16px tall with its baseline at 13, and a 24px button that centres it, with `display: flex; align-items: center` or equal padding, puts the baseline at 17.",
    ],
    aliases: ["leading distribution", "half-leading", "baseline position"],
    related: ["line-metrics", "line-height", "vertical-align"],
  }),
  nativeSh("text-box", "Sets the trimmed sides and the font metrics used for trimming.", {
    since: "0.7.0",
    notes: ["`normal` resets both longhands. Supplying only an edge sets `text-box-trim: trim-both`."],
    limitations: ["Trims the lines and uses the font metrics supported by the longhands."],
    related: ["text-box-trim", "text-box-edge", "line-height"],
  }),
  nativeProp("text-box-trim", "Trims above the first line and below the last line using font metrics.", {
    since: "0.7.0",
    values: [v("none", OK), v("trim-start", OK), v("trim-end", OK), v("trim-both", OK)],
    notes: [
      "Where a block comes first or last inside the element, its line is trimmed, to its own `text-box-edge`. Padding or a border on that side of the nested block, or an empty block before it, leaves the line whole, as in a browser.",
    ],
    related: ["text-box", "text-box-edge", "line-height"],
  }),
  nativeProp("text-box-edge", "Chooses the font metrics used to trim a text box.", {
    since: "0.7.0",
    values: [
      v("auto", OK),
      v("text", OK),
      v("cap", OK),
      v("ex", OK),
      v("cap alphabetic", OK),
      v("ideographic", NO),
      v("ideographic-ink", NO),
    ],
    notes: [
      "`auto` uses the ascent and descent. `cap` and `ex` fall back to ascent if the primary face lacks the requested metric. `alphabetic` is a block-end edge and is paired with `text`, `cap`, or `ex`.",
    ],
    limitations: ["Ideographic metrics and `line-fit-edge` are unavailable."],
    related: ["text-box", "text-box-trim"],
  }),
  nativeProp("letter-spacing", "Sets extra space between characters.", {
    limitations: ["A percentage is not supported."],
    related: ["word-spacing"],
  }),
  nativeProp("word-spacing", "Sets extra space between words.", {
    limitations: ["A percentage is not supported."],
    related: ["letter-spacing"],
  }),
  nativeProp("color", "Sets the color of an element's text and the value of `currentColor`.", {
    animates: "interpolated",
    related: ["keyword-currentcolor"],
  }),
  nativeProp("text-align", "Sets the horizontal alignment of the lines of text in a block.", {
    values: [v("left", OK), v("right", OK), v("center", OK), v("start", OK), v("end", OK), v("justify", OK)],
    notes: [
      "Justification expands word separators, including nonbreaking spaces, and gaps around Han characters and kana. Tabs keep their stops. A final line, a line ending in a forced break or a line with no gaps keeps its natural spacing.",
    ],
    related: ["text-align-last", "text-justify"],
  }),
  prop("text-align-last", NO, "Sets the alignment of the last line of a block.", { related: ["text-align"] }),
  prop("text-justify", NO, "Sets how justified text distributes its spacing.", {
    notes: ["The renderer always chooses gaps automatically. Explicit justification modes are unsupported."],
    related: ["text-align"],
  }),
  nativeProp(
    "text-indent",
    "Offsets the first line of a block by a length or a percentage. Negative values move it outside the starting edge.",
  ),
  nativeProp("text-transform", "Changes the case of text: uppercase, lowercase or capitalized."),
  nativeProp("text-transition", "Rolls the digits of a number to their new value when the text changes.", {
    since: "0.15.0",
    skathiOnly: true,
    values: [
      v("none", OK, "The initial value: a new text is shown at once."),
      v(
        "numeric <time> <timing-function>?",
        OK,
        "How long a digit rolls and on what curve, as in `transition`: `numeric 300ms`, `numeric 300ms ease-out`, `numeric 400ms spring(0.2)`. The timing function is `ease` when left out. `spring(<mass> <stiffness> <damping>)` needs no time.",
      ),
    ],
    notes: [
      "Not inherited: put it on the element that holds the text. Digits roll up when the number grows and down when it falls; characters that stay only move to their new place.",
      "Digits are matched by place value, so `99` to `100` adds a digit on the left. Group separators, decimal marks, signs, currencies, percent signs, units such as `K` and `MB`, times such as `09:59`, several numbers in one text and the digits of other scripts are understood.",
      "The new text is there at once for the DOM, selection, copying, assistive technology and layout. Only the drawing is on its way, so a roll costs no style or layout work per frame.",
      "The element takes its new size at once. Its glyphs, and the boxes and text beside it in the same line of its parent, glide to their new places; boxes further out take theirs at once.",
      "In a sentence such as `You have <b>1,204</b> new messages`, everything on the line of the number glides, in nested inline elements too, and the background and the border of an inline element grow with its digits.",
      "A change during a roll goes on from what is on screen, and `spring()` keeps its speed.",
    ],
    limitations: [
      "A text without a matching number, a text that wraps and a text cut with an ellipsis change at once. So does a number in a sentence that goes to another line, or whose line is justified.",
      "Digits of different widths move their neighbours. `font-variant-numeric: tabular-nums` keeps them still.",
      "It starts no transition events.",
    ],
    aliases: ["numericText", "number flow", "odometer", "animated counter", "rolling digits"],
    related: ["font-variant-numeric", "layout-transition", "function-spring", "media-prefers-reduced-motion"],
  }),
  nativeSh(
    "text-decoration",
    "Draws lines on text, setting their kind, style, color and thickness in one declaration.",
    {
      notes: ["Use `text-decoration-line: none` to undo a decoration."],
      related: ["text-decoration-line", "text-decoration-style", "text-decoration-color", "text-decoration-thickness"],
    },
  ),
  prop("text-decoration-line", OK, "Sets which lines are drawn on text: underline, overline or line-through.", {
    values: [
      v("underline", OK),
      v("line-through", OK),
      v("none", OK, "Undoes an earlier decoration."),
      v("overline", OK),
    ],
    related: ["text-decoration"],
  }),
  prop("text-decoration-style", OK, "Sets the style of text decoration lines: solid, double, dotted, dashed or wavy.", {
    values: [v("solid", OK), v("wavy", OK), v("dotted", OK), v("dashed", OK), v("double", OK)],
    related: ["text-decoration"],
  }),
  nativeProp("text-decoration-color", "Sets the color of text decoration lines.", {
    animates: "interpolated",
    related: ["text-decoration"],
  }),
  nativeProp("text-decoration-thickness", "Sets the thickness of text decoration lines.", {
    notes: ["`auto` and `from-font` use the selected font's underline thickness. Percentages are relative to 1em."],
    related: ["text-decoration", "text-underline-offset"],
  }),
  nativeProp("text-underline-offset", "Offsets an underline from the text. Negative lengths raise it.", {
    related: ["text-decoration", "text-underline-position"],
  }),
  nativeProp("text-decoration-skip-ink", "Accepts `none`. Underlines run continuously across glyph ink.", {
    values: [v("none", OK), v("auto", NO)],
    limitations: ["The underline is one unbroken line."],
    related: ["text-decoration"],
  }),
  prop("text-underline-position", NO, "Sets where an underline is placed relative to its text.", {
    limitations: ["The underline is one unbroken line."],
    related: ["text-underline-offset"],
  }),
  nativeProp("text-shadow", "Adds shadows to text.", {
    notes: ["Several shadows, with blur, are supported."],
    limitations: ["A list of more than four shadows snaps instead of animating."],
    animates: "interpolated",
  }),
  sh("text-emphasis", NO, "Draws emphasis marks above or below characters."),
  nativeProp("white-space", "Sets how white space and line breaks in text are collapsed and wrapped.", {
    notes: [
      "All values are supported.",
      "On an `<sk-editor>`, `pre` and `nowrap` turn off soft wrapping and lines scroll sideways; the other values wrap. Spaces are always kept there, and an ancestor's value does not reach it.",
    ],
    values: [
      v(
        "break-spaces",
        PART,
        "As `pre-wrap`, but the spaces at the end of a line count in its width. A line does not break between spaces.",
      ),
    ],
    related: ["white-space-collapse", "text-wrap", "tab-size"],
  }),
  prop("white-space-collapse", NO, "Sets how white space in text is collapsed.", {
    related: ["white-space"],
  }),
  nativeSh("text-wrap", "Sets whether and how text wraps.", {
    related: ["text-wrap-mode", "text-wrap-style", "white-space"],
  }),
  nativeProp("text-wrap-mode", "Sets whether text wraps.", {
    related: ["text-wrap", "white-space"],
  }),
  nativeProp("text-wrap-style", "Sets how wrapped text is balanced across lines.", {
    related: ["text-wrap"],
    values: [
      v("balance", OK, "Balances up to six lines. Longer blocks wrap normally."),
      v("pretty", PART, "Uses normal wrapping."),
    ],
    aliases: ["text-wrap: balance", "text-wrap: pretty"],
  }),
  nativeProp("word-break", "Sets where lines may break inside words.", { related: ["overflow-wrap"] }),
  nativeProp("overflow-wrap", "Sets whether an unbreakable word may break to keep it from overflowing its box.", {
    aliases: ["word-wrap"],
    related: ["word-break"],
  }),
  prop("line-break", NO, "Sets the strictness of line-breaking rules for CJK text."),
  prop("hyphenate-character", NO, "Sets the character shown at the end of a hyphenated line.", {
    related: ["hyphens"],
  }),
  nativeProp("hyphens", "Sets whether words are hyphenated when text wraps.", {
    limitations: ["Breaks only at soft hyphens (`&shy;`): there is no dictionary."],
  }),
  nativeProp("text-overflow", "Sets how text that overflows its box is signalled, for example with an ellipsis.", {
    values: [v("ellipsis", OK), v("clip", OK, "Removes an earlier ellipsis."), v("a custom string", NO)],
    related: ["line-clamp", "white-space", "overflow"],
  }),
  nativeSh("line-clamp", "Limits a block's content to a number of lines and ends the last one with an ellipsis.", {
    limitations: ["Use `none` or `unset` to remove a clamp. A zero line count is invalid."],
    related: ["text-overflow"],
  }),
  nativeProp("vertical-align", "Moves an inline box up or down in its line of text.", {
    values: [
      v("baseline", OK, "The box's baseline on the line's; a box with no text aligns its bottom edge."),
      v("middle", OK, "The box's middle at the baseline plus half the x-height of the line's text."),
      v("text-top, text-bottom", OK, "The box's top or bottom on the top or bottom of the line's font."),
      v("top, bottom", OK, "The box's top or bottom on the top or bottom of its line."),
      v("sub, super", OK, "`<sub>` and `<sup>` have them by default, with `font-size: smaller`."),
      v(
        "<length>, <percentage>",
        OK,
        "Raises the box; a percentage is of its line height. A negative value lowers it.",
      ),
    ],
    notes: [
      "Applies to the elements in a line of text (`<span>`, `<sup>`, `<img>`, an `inline-block`) and to the atoms of an `<sk-editor>`. The line grows to hold what moves.",
      "The baseline of an `inline-block` is its last line's, or its bottom margin edge when it has no text or its `overflow` is `hidden`, `auto` or `scroll`. An `inline-flex` or `inline-grid` box has its first line's.",
      "Not inherited. Ignored on block-level, flex and grid items, as in CSS.",
    ],
    limitations: ["Table cells: there is no table layout."],
  }),
  nativeProp("tab-size", "Sets the width of a tab character.", {
    notes: [
      "A number is that many space widths of the tab's font, letter and word spacing included; a length is a fixed distance. Applies to text, `<textarea>` and `<sk-editor>`.",
    ],
    limitations: ["In wrapped text, tab stops are measured from the start of the hard line, not of each wrapped row."],
    since: "0.8.0",
    related: ["white-space"],
  }),
  nativeProp("-webkit-text-fill-color", "Sets the fill color of text, separately from `color`.", {
    notes: ["Use it with `background-clip: text` for gradient text."],
    related: ["background-clip", "webkit-text-stroke"],
  }),
  sh("-webkit-text-stroke", NO, "Draws an outline around the glyphs of text.", {
    aliases: ["-webkit-text-stroke-width", "-webkit-text-stroke-color"],
  }),
  prop("direction", NO, "Sets the direction of text and of the inline axis: left-to-right or right-to-left.", {
    limitations: ["Left-to-right, horizontal text only."],
    aliases: ["rtl"],
    related: ["unicode-bidi", "writing-mode"],
  }),
  prop("unicode-bidi", NO, "Sets how bidirectional text in an element is ordered.", {
    limitations: ["Left-to-right, horizontal text only."],
    related: ["direction"],
  }),
  prop("writing-mode", PART, "Sets whether lines of text are laid out horizontally or vertically.", {
    notes: ["SVG text supports vertical writing with `vertical-rl` and `vertical-lr`.", SVG_STYLE_ONLY],
    limitations: ["App layout uses horizontal writing."],
    aliases: ["vertical text"],
    related: ["text-orientation", "direction"],
  }),
  prop("text-orientation", NO, "Sets the orientation of characters in vertical text.", {
    limitations: ["Left-to-right, horizontal text only."],
    related: ["writing-mode"],
  }),
  prop(
    "text-rendering",
    PART,
    "Hints what to optimize for when rendering text: speed, legibility or geometric precision.",
    {
      notes: ["On SVG text, `optimizeSpeed` changes glyph rasterization.", SVG_STYLE_ONLY],
      limitations: ["App text uses the platform's text rendering."],
    },
  ),
  prop(
    "font-smoothing",
    PART,
    "Sets whether text is antialiased in grayscale or with subpixel (ClearType) rendering.",
    {
      notes: [
        "Inherited. Set the app-wide default on the root element: `html { font-smoothing: antialiased }`.",
        'Under `"textRendering": "skathi-mode"` in sk.config.json, the default on Windows and Linux, text is always grayscale and drawn as on macOS: `auto` and `subpixel-antialiased` thicken light text by its colour, and `antialiased` turns that off. The Windows and Linux rules below are those of `"optimized"`.',
        "`auto` keeps the platform rule. On Windows that is ClearType when the system has it on and the window has an opaque backdrop, and grayscale otherwise; the default Mica backdrop is not opaque, so a default window draws grayscale text.",
        "`antialiased` always draws grayscale.",
        "`subpixel-antialiased` draws ClearType on Windows whenever the system has it on, in a Mica or transparent window too. It is right only over opaque content: give the text, or a box behind it, an opaque background. Over a see-through part of the window the glyph edges keep their colour fringes against whatever shows through.",
        "`-webkit-font-smoothing` is read as `font-smoothing`; `sk check` suggests the unprefixed spelling.",
        "On Linux the values follow the Windows rules, with subpixel text when the GPU supports dual-source blending.",
        "On macOS text is always grayscale, as in native apps. `auto` and `subpixel-antialiased` draw it the way AppKit does: CoreGraphics thickens each glyph by an amount its colour selects, light text the most. `antialiased` turns that thickening off, as `-webkit-font-smoothing: antialiased` does in Safari, so text is thinner, light text on a dark ground most of all. With font smoothing turned off in System Settings no text is thickened.",
      ],
      limitations: [
        "Text in a box drawn through its own layer, such as one with `clip-path`, a colour `filter` or a view transition snapshot, draws grayscale.",
      ],
      aliases: ["-moz-osx-font-smoothing", "font-smooth", "ClearType", "subpixel antialiasing"],
      related: ["text-rendering", "font-dilation"],
    },
  ),
  nativeProp("font-dilation", "Sets how much weight glyph edges get for the colour of the text.", {
    skathiOnly: true,
    platforms: { windows: OK, macos: NO, linux: PART },
    values: [
      v(
        "auto",
        OK,
        "The platform's correction, which leaves light text on a dark ground thinner than dark text on a light one.",
      ),
      v("luminance", OK, "More weight the lighter the text, in five steps of its luminance; dark text is unchanged."),
    ],
    notes: [
      "Inherited. Set it on the root to apply it across the app: `html { font-dilation: luminance }`.",
      'It applies under `"textRendering": "optimized"` in sk.config.json. Under `"skathi-mode"`, the default on Windows and Linux, it changes nothing: glyphs there are already thickened by their colour, as on macOS.',
      "It works with grayscale and ClearType text alike. Light-on-dark text at 14px gains about 6 to 15% ink, depending on the display scale and `font-smoothing`.",
      "It changes how the rasterized glyph is blended, not the glyph itself, so it costs no glyph cache space.",
      "It is not an accessibility contrast setting: it does not change colours, and `prefers-contrast` is unrelated.",
    ],
    limitations: [
      "On macOS it changes nothing: CoreGraphics already thickens each glyph by its colour, in the same five steps of luminance, and the result is blended as is.",
      'On Linux, under `"optimized"`, it is built into the renderer but has not been checked on a Linux display.',
    ],
    aliases: ["font dilation", "stem darkening", "light text weight"],
    related: ["font-smoothing", "text-rendering"],
  }),
  prop("quotes", NO, "Sets the quotation marks used by `open-quote` and `close-quote`."),
  prop("initial-letter", NO, "Sets the size and sink of drop caps and raised initial letters."),
  prop("ruby-position", NO, "Sets where ruby annotations are placed relative to their base text.", {
    aliases: ["ruby-*"],
    related: ["ruby-align"],
  }),
  prop("ruby-align", NO, "Sets how ruby annotations are distributed over their base text.", {
    aliases: ["ruby-*"],
    related: ["ruby-position"],
  }),
]);

const color = section("Color", [
  kw("named-colors", "Named colors", OK, "Keywords such as `red` or `rebeccapurple` that name a color.", {
    related: ["hex-colors", "function-rgb"],
  }),
  kw(
    "hex-colors",
    "Hex colors",
    OK,
    "A color written as hexadecimal red, green, blue and optional alpha digits, such as `#ff8800`.",
    { aliases: ["#rgb", "#rrggbb", "hex"], related: ["function-rgb"] },
  ),
  fn("rgb()", OK, "Defines a color by its red, green and blue channels and an optional alpha.", {
    aliases: ["rgba()"],
    related: COLOR_FUNCTIONS.filter((s) => s !== "function-rgb"),
  }),
  fn("hsl()", OK, "Defines a color by its hue, saturation and lightness and an optional alpha.", {
    aliases: ["hsla()"],
    related: ["function-rgb", "function-hwb"],
  }),
  kw("keyword-transparent", "transparent", OK, "A fully transparent color."),
  kw("keyword-currentcolor", "currentColor", OK, "Uses the element's `color` value as a color in another property.", {
    notes: ["Box and text shadows follow changes to the text color."],
    related: ["color", "box-shadow"],
  }),
  ...(
    [
      ["hwb()", "Defines a color by its hue, whiteness and blackness."],
      ["lab()", "Defines a color in the CIE Lab color space."],
      ["lch()", "Defines a color in the CIE LCH color space by lightness, chroma and hue."],
      ["oklab()", "Defines a color in the perceptual Oklab color space."],
      ["oklch()", "Defines a color in the perceptual Oklab color space by lightness, chroma and hue."],
      ["color()", "Defines a color in a named color space such as `display-p3` or `srgb`."],
    ] as const
  ).map(([name, summary]) =>
    fn(name, OK, summary, {
      notes: ["Works in every color property."],
      related: COLOR_FUNCTIONS.filter((s) => s !== `function-${name.slice(0, -2)}`),
    }),
  ),
  fn("color-mix()", OK, "Mixes two colors in a given color space.", { related: ["feature-relative-colors"] }),
  feat(
    "feature-relative-colors",
    "Relative colors",
    OK,
    "Derives a new color from an origin color by adjusting its channels, as in `rgb(from red r g b / 50%)`.",
    {
      notes: ["The origin can be a literal color, `currentColor` or a `var()`."],
      aliases: ["from", "relative color syntax"],
      related: ["function-color-mix", "function-rgb", "function-oklch"],
    },
  ),
  fn("light-dark()", OK, "Returns one of two colors depending on whether a light or dark color scheme is in use.", {
    since: "0.4.0",
    notes: [
      "Resolves per element from its used `color-scheme`: the dark color when the scheme lists `dark` and the window theme is dark (`appWindow.theme`, or the system setting under `system`), or when it lists only `dark`.",
      "Under `color-scheme: normal`, the initial value, it is the light color, as in browsers: declare `color-scheme: light dark` on `:root` to follow the theme.",
      "Updates live when the theme changes. Works in any color, inside `var()`, `color-mix()`, gradients and shadows.",
    ],
    limitations: ["In `@keyframes`, the light color is used."],
    related: ["media-prefers-color-scheme", "color-scheme"],
  }),
  kw(
    "system-colors",
    "System colors",
    NO,
    "Keywords such as `Canvas` or `AccentColor` that resolve to colors of the user's system.",
    { aliases: ["Canvas", "CanvasText", "AccentColor", "ButtonFace"] },
  ),
  nativeProp("color-scheme", "Declares which color schemes, light or dark, an element can be rendered in.", {
    since: "0.4.0",
    values: [
      v("normal", OK, "Light."),
      v("light", OK),
      v("dark", OK),
      v("light dark", OK, "Follows the window theme."),
      v("only", OK, "Accepted; Skathi never forces colors, so it changes nothing."),
    ],
    notes: [
      "Inherited: set it on `:root` for the whole app, or on any element for its subtree.",
      "Drives `light-dark()` and the controls Skathi draws: checkboxes, radio buttons, range inputs, color inputs, the file input's button and the `<select>` popup take dark colors under a dark scheme.",
      "Under `normal`, those controls keep their defaults: the `<select>` popup follows the window theme and the others are light.",
      "`getComputedStyle(el).colorScheme` reads the computed value.",
    ],
    limitations: [
      "Scrollbars and text inputs take their colors from the text color, not from the scheme.",
      "The window's background and title bar follow `appWindow.theme`, not `color-scheme`.",
    ],
    related: ["function-light-dark", "media-prefers-color-scheme"],
  }),
  prop("forced-color-adjust", NO, "Sets whether an element's colors may be overridden in forced-colors mode.", {
    related: ["media-forced-colors"],
  }),
  prop("print-color-adjust", NO, "Sets whether the browser may adjust colors to save ink when printing.", {
    aliases: ["-webkit-print-color-adjust"],
  }),
  nativeProp("dynamic-range-limit", "Limits how bright high dynamic range (HDR) content in an element may be.", {
    since: "0.4.0",
    values: [
      v("standard", OK, "No brighter than SDR white."),
      v("constrained", OK, "Up to twice SDR white, one stop of headroom."),
      v("no-limit", OK, "The display's full headroom; the initial value."),
      v("dynamic-range-limit-mix()", OK),
    ],
    notes: [
      "Parsed, computed and inherited; `getComputedStyle(el).dynamicRangeLimit` reads it, with a mix written as `dynamic-range-limit-mix()`.",
      "An `<sk-surface>` producer reads it from `SurfaceInfo::dynamic_range_limit`, and `SurfaceInfo::content_headroom()` turns it into the brightest value a frame should reach on the surface's display, such as a video player's target peak.",
      "On Windows and macOS, a window on an HDR display shows an `<sk-surface>`'s half-float frames above SDR white, each element's clamped to the headroom its `dynamic-range-limit` allows.",
      "It also bounds the element's own colors above SDR white, those that compute to `color(srgb …)` or `color(srgb-linear …)`: text, backgrounds, gradients, borders, outlines, shadows, form controls and `currentColor` icons. `standard` paints them at SDR white and `no-limit` lets them reach as far as the display can. An element painted apart from its ancestors (fullscreen, a popup, a pop-out window, a context menu) takes the limit its ancestors in the document give it.",
      "A color is clipped per channel, so `color(srgb-linear 4 2 1)` under `constrained` paints as `color(srgb-linear 2 2 1)`, the way an 8-bit window clips at white.",
      "A page color does not switch the window to HDR: it shows above SDR white only while the window draws HDR, because [`appWindow.hdrOutput`](/window-api/hdr-output/) asked for it or for a half-float `<sk-surface>`, and is plain SDR white otherwise.",
      "While the window draws HDR, the display's current headroom bounds everything in it, the page and `<sk-surface>` frames alike: when the system lowers it, as macOS does in a bright room or on battery, nothing is brighter than it allows.",
    ],
    limitations: [
      "It has no effect on `<video>` and images, which are SDR.",
      "Inline SVG is rasterized in 8 bits and stays at SDR white, its shapes and paths included, unless every shape in it is painted with `currentColor`. Polychrome sprites and shader effects stay at SDR white too.",
      "Bounded by the window's live headroom but not by the element's limit: colors passed to a shader effect as parameters, a snapshot of content painted under another element's limit (such as a view transition's), and the middle of an Oklab gradient between two stops within the limit, which can pass it.",
      "For page colors a `dynamic-range-limit-mix()` resolves against the most the display can show; for `<sk-surface>` frames, against its current headroom.",
      "Linux windows draw SDR, so there only a surface's producer acts on it.",
      "Transitions and animations of it snap to the end value.",
    ],
    aliases: ["hdr", "high dynamic range"],
    related: ["function-dynamic-range-limit-mix", "media-dynamic-range"],
  }),
  fn("dynamic-range-limit-mix()", OK, "Mixes `dynamic-range-limit` keywords by percentage.", {
    since: "0.4.0",
    notes: [
      "`dynamic-range-limit-mix(standard 30%, no-limit 70%)` takes two or more limits, each a keyword or another mix, with percentages that are normalized when they do not sum to 100%.",
      "The limits mix in stops of brightness: half `standard` and half `no-limit` on a display with four stops of headroom allows two.",
    ],
    related: ["dynamic-range-limit"],
  }),
]);

const backgrounds = section("Backgrounds and borders", [
  nativeProp("background-color", "Sets the background color of an element.", {
    notes: ["Several layers are supported."],
    animates: "interpolated",
    related: ["background"],
  }),
  nativeSh("background", "Sets every background property, for one or several layers, in one declaration.", {
    notes: ["Several layers are supported."],
    related: [
      "background-color",
      "background-image",
      "background-size",
      "background-repeat",
      "background-position",
      "background-clip",
    ],
  }),
  nativeProp("background-image", "Sets one or more images or gradients as the background of an element.", {
    values: [
      v("url()", OK, "Raster images and SVG."),
      v("gradients", OK),
      v("image-set()", NO, "Write one `url()` or a standard gradient."),
      v("cross-fade()", NO, "Write one `url()` or a standard gradient."),
      v("element()", NO, "Write one `url()` or a standard gradient."),
      v("-webkit-gradient()", NO, "Write one `url()` or a standard gradient."),
    ],
    limitations: ["An animated GIF shows only its first frame."],
    related: ["background", ...GRADIENTS],
  }),
  ...(
    [
      ["linear-gradient()", "Creates an image of colors that transition along a straight line."],
      ["radial-gradient()", "Creates an image of colors that radiate from an origin."],
      ["conic-gradient()", "Creates an image of colors that rotate around a center point."],
      ["repeating-linear-gradient()", "Creates a linear gradient that repeats to fill its area."],
      ["repeating-radial-gradient()", "Creates a radial gradient that repeats to fill its area."],
      ["repeating-conic-gradient()", "Creates a conic gradient that repeats to fill its area."],
    ] as const
  ).map(([name, summary]) =>
    fn(name, OK, summary, {
      notes: [GRADIENT_NOTE, GRADIENT_SPACE],
      related: GRADIENTS.filter((s) => s !== `function-${name.slice(0, -2)}`),
      aliases: ["gradient"],
    }),
  ),
  fn("mesh-gradient()", OK, "Creates an image from a grid of colored points, joined smoothly in both directions.", {
    since: "0.15.0",
    skathiOnly: true,
    notes: [
      "Write the number of columns and rows, then a color and an optional position for each point, row by row. A point without a position lies on the even grid.",
      GRADIENT_SPACE,
      "Works in `background`, `background-image`, `mask` and `mask-image`, with their size, position and repeat, and with `background-clip: text`.",
      "Positions and colors animate in transitions, `@keyframes` and `element.animate()` between grids of the same size.",
    ],
    limitations: ["A grid has 2 to 16 columns and rows."],
    animates: "interpolated",
    related: ["background-image", "mask-image", ...GRADIENTS.filter((s) => s !== "function-mesh-gradient")],
    aliases: ["mesh gradient", "gradient"],
  }),
  fn("image-set()", NO, "Picks the most suitable image from a set, for example by screen resolution.", {
    workaround: "Write one `url()` or a standard gradient.",
    aliases: ["-webkit-image-set()"],
    related: ["background-image"],
  }),
  fn("cross-fade()", NO, "Blends two or more images at given transparencies.", {
    workaround: "Write one `url()` or a standard gradient.",
    related: ["background-image"],
  }),
  fn("element()", NO, "Uses the rendering of another element as an image.", {
    workaround: "Write one `url()` or a standard gradient.",
    related: ["background-image"],
  }),
  fn("-webkit-gradient()", NO, "WebKit's legacy syntax for linear and radial gradients.", {
    workaround: "Write a standard gradient.",
    related: ["function-linear-gradient", "function-radial-gradient"],
  }),
  nativeProp("background-size", "Sets the size of background images.", {
    related: ["background"],
  }),
  nativeProp("background-repeat", "Sets how background images repeat.", {
    values: [v("space", PART, "Repeats as `repeat`."), v("round", PART, "Repeats as `repeat`.")],
    related: ["background"],
  }),
  ...["background-position", "background-position-x", "background-position-y"].map((name) =>
    (name === "background-position" ? sh : prop)(
      name,
      PART,
      name === "background-position"
        ? "Sets the starting position of background images."
        : `Sets the ${name.endsWith("x") ? "horizontal" : "vertical"} starting position of background images.`,
      {
        limitations: ["An offset from the right or bottom edge (`right 10px`) sits flush against that edge."],
        workaround: "Use `left` / `top` offsets or a percentage.",
        related: ["background-position", "background-position-x", "background-position-y", "background"].filter(
          (s) => s !== name,
        ),
      },
    ),
  ),
  nativeProp(
    "background-clip",
    "Sets which box a background extends under: border, padding, content, or the text itself.",
    {
      values: [v("text", OK), v("border-box", OK), v("padding-box", OK), v("content-box", OK)],
      aliases: ["background-clip: text", "gradient text"],
      related: ["webkit-text-fill-color", "background-origin"],
    },
  ),
  nativeProp("background-origin", "Sets which box background images are sized and positioned from.", {
    values: [v("border-box", OK), v("padding-box", OK), v("content-box", OK)],
    aliases: ["gradient border"],
    related: ["background-clip", "background-size", "background-position"],
  }),
  prop(
    "background-attachment",
    NO,
    "Sets whether a background scrolls with its element or stays fixed to the viewport.",
    { limitations: ["Ignored without an advisory."] },
  ),
  prop("background-blend-mode", NO, "Sets how an element's background layers blend with each other.", {
    related: ["mix-blend-mode"],
  }),
  nativeSh("border", "Sets the width, style and color of an element's border, on all sides or one side.", {
    related: ["border-width", "border-style", "border-color", "border-radius"],
    aliases: ["border-top", "border-right", "border-bottom", "border-left"],
  }),
  nativeSh("border-width", "Sets the width of an element's border.", {
    animates: "interpolated",
    related: ["border"],
    aliases: ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"],
  }),
  nativeSh("border-color", "Sets the color of an element's border.", {
    animates: "interpolated",
    related: ["border"],
    aliases: ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"],
  }),
  sh("border-style", PART, "Sets the line style of an element's border.", {
    notes: ["Each side has its own style. A double border thinner than three CSS pixels draws solid."],
    values: [
      v("solid", OK),
      v("dashed", OK),
      v("none", OK),
      v("hidden", OK),
      v("dotted", OK),
      v("double", OK),
      v("groove", PART, "Drawn solid."),
      v("ridge", PART, "Drawn solid."),
      v("inset", PART, "Drawn solid."),
      v("outset", PART, "Drawn solid."),
    ],
    related: ["border"],
    aliases: ["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"],
  }),
  sh("border-radius", PART, "Rounds the corners of an element's border box.", {
    notes: [
      "Lengths and `%` are supported, on the shorthand and the corner longhands.",
      "Overlapping radii shrink proportionally. Very large equal radii produce a circle or a pill.",
    ],
    limitations: [
      "An elliptical corner is drawn as a circle of the smaller radius.",
      "Each corner is capped at half the box's shorter side.",
    ],
    animates: "interpolated",
    related: ["corner-shape", "border-start-start-radius"],
    aliases: [
      "border-top-left-radius",
      "border-top-right-radius",
      "border-bottom-right-radius",
      "border-bottom-left-radius",
    ],
  }),
  sh("corner-shape", PART, "Sets the shape of rounded corners, such as bevel, scoop or squircle.", {
    since: "0.4.0",
    notes: [
      "All six keywords and `superellipse()` with a number, `infinity` or `-infinity` are supported, on the shorthand, the corner longhands and the side shorthands.",
      "Shapes interpolate along the curve's half corner, as browsers do.",
      "The `corner` and `corner-top-left`-style shorthands that set radius and shape together are not supported, as in browsers.",
    ],
    limitations: [
      "Corners stay circular: an elliptical radius is drawn as a circle of the smaller radius.",
      "A blurred `box-shadow` around a shaped corner is approximated. It is exact for straight edges and round corners.",
      "Between `scoop` and `bevel` (`superellipse()` from -1 to 0), the inner border edge and the overflow clip approximate the curve with a superellipse.",
      "Dashed borders space their dashes along an estimated length of a shaped corner.",
      "`<img>`, `<video>` and other replaced content are clipped with the same shape at the padding box's radius.",
      "A `--shading` effect that draws its element's content clips that content to round corners under a shaped `overflow` ancestor.",
      "The flow-relative longhands are mapped left-to-right, top-to-bottom.",
    ],
    animates: "interpolated",
    related: ["border-radius"],
    aliases: [
      "corner-top-left-shape",
      "corner-top-right-shape",
      "corner-bottom-right-shape",
      "corner-bottom-left-shape",
      "corner-start-start-shape",
      "corner-start-end-shape",
      "corner-end-start-shape",
      "corner-end-end-shape",
      "corner-top-shape",
      "corner-right-shape",
      "corner-bottom-shape",
      "corner-left-shape",
      "corner-block-start-shape",
      "corner-block-end-shape",
      "corner-inline-start-shape",
      "corner-inline-end-shape",
      "superellipse()",
      "squircle",
    ],
  }),
  sh("border-image", NO, "Draws an image or gradient in place of an element's border.", {
    workaround: "For a gradient border, use `background` with `mask` (see Effects), or a wrapper with padding.",
    aliases: [
      "border-image-source",
      "border-image-slice",
      "border-image-width",
      "border-image-outset",
      "border-image-repeat",
      "gradient border",
    ],
    related: ["mask", "border"],
  }),
  ...OUTLINES.map((name) =>
    (name === "outline" ? sh : prop)(
      name,
      OK,
      {
        outline: "Draws a line outside an element's border, setting its width, style and color in one declaration.",
        "outline-width": "Sets the width of an element's outline.",
        "outline-color": "Sets the color of an element's outline.",
        "outline-style": "Sets the line style of an element's outline.",
        "outline-offset":
          "Sets the gap from the border to the outline. Negative values move the outline inside the box.",
      }[name] ?? "",
      { related: OUTLINES.filter((s) => s !== name) },
    ),
  ),
  prop("box-decoration-break", OK, "Sets how the decoration of an inline text box continues across a line break.", {
    values: [
      v("slice", OK, "Paint one continuous decoration and cut it at each line break."),
      v("clone", OK, "Give each line its own padding, border, background and shadow."),
    ],
    aliases: ["-webkit-box-decoration-break"],
  }),
]);

const effects = section("Effects", [
  nativeProp("box-shadow", "Adds shadows around or inside an element's box.", {
    notes: [
      "Several shadows, `inset`, spread and `none` are supported. The color defaults to `currentColor`.",
      "Shadow lists interpolate shadow by shadow, the shorter list padded with transparent shadows; a pair where only one is `inset` snaps.",
    ],
    limitations: ["A list of more than six shadows snaps instead of animating."],
    animates: "interpolated",
    related: ["text-shadow", "keyword-currentcolor"],
  }),
  nativeProp("opacity", "Sets how transparent an element is, together with its content.", {
    notes: ["A number or a percentage."],
    animates: "interpolated",
  }),
  nativeProp("filter", "Applies graphical effects such as blur, drop shadows or color changes to an element.", {
    values: [
      v("blur()", PART, "On a box with no children and a solid background."),
      v("drop-shadow()", PART, "On a box with an opaque solid background, and on inline `<svg>`."),
      v("brightness()", OK, undefined, "0.15.0"),
      v("grayscale()", OK, undefined, "0.15.0"),
      v("url(#id)", OK, "To an SVG `feColorMatrix`: one filter, in the same document."),
      ...["contrast()", "invert()", "sepia()", "saturate()", "hue-rotate()", "opacity()"].map((f) =>
        v(f, PART, SVG_FILTER),
      ),
    ],
    limitations: [
      "App stylesheets support `brightness()`, `grayscale()`, `blur()`, `drop-shadow()` and a local `url(#id)` referencing an SVG `feColorMatrix`. Color filters on SVG shapes must be set inside the SVG.",
    ],
    aliases: [
      "blur()",
      "drop-shadow()",
      "grayscale()",
      "brightness()",
      "contrast()",
      "invert()",
      "sepia()",
      "saturate()",
      "hue-rotate()",
    ],
    animates: "interpolated",
    related: ["backdrop-filter", "shading"],
  }),
  nativeProp("backdrop-filter", "Blurs or changes the colors of the area behind an element.", {
    values: [
      v("none", OK),
      v("blur()", OK),
      v("brightness()", OK, undefined, "0.15.0"),
      v("grayscale()", OK, undefined, "0.15.0"),
      v("saturate()", OK, undefined, "0.13.0"),
    ],
    limitations: [
      "Use `blur()`, `brightness()`, `grayscale()` and `saturate()`, alone or in a list. Other functions are dropped.",
    ],
    aliases: ["frosted glass"],
    animates: "interpolated",
    related: ["filter"],
  }),
  prop("mix-blend-mode", NO, "Sets how an element's content blends with what is behind it.", {
    values: [
      { ...v("normal", OK, "The default paint order is unchanged."), defaultOnly: true },
      v(
        "plus-lighter",
        "unsupported",
        "Only the snapshots painted by `::view-transition-old()` and `::view-transition-new()` can add their colors.",
      ),
      v(
        "multiply",
        "unsupported",
        "Styles inside an SVG can blend overlapping shapes. App stylesheets reject this value.",
      ),
      v("other modes in app stylesheets", NO, "Print an advisory and change nothing."),
    ],
    related: ["background-blend-mode", "isolation", "pseudo-view-transition"],
  }),
  nativeProp("isolation", "Creates a new stacking context, so blending inside it does not reach what is behind it.", {
    related: ["mix-blend-mode"],
  }),
  nativeProp("clip-path", "Clips an element to a shape, hiding what is outside it.", {
    limitations: ["App stylesheets cannot use a `url()` clip reference, `xywh()` or `rect()`."],
    values: [
      v("inset()", OK),
      v("circle()", OK),
      v("ellipse()", OK),
      v("polygon()", OK),
      v("path()", OK),
      v("a box keyword", OK),
      v(
        "url(#id)",
        PART,
        "On an SVG shape, its inline style, presentation attribute or a stylesheet inside the SVG can reference a local `<clipPath>`.",
      ),
      v("xywh()", NO),
      v("rect()", NO),
    ],
    related: ["clip", "mask"],
  }),
  nativeProp("clip", "Clips an absolutely positioned element to a rectangle; superseded by `clip-path`.", {
    values: [v("rect()", PART, "Only the empty rect of the visually-hidden idiom.")],
    limitations: ["Only the empty `rect()` of the visually-hidden idiom works."],
    related: ["clip-path"],
  }),
  ...(
    [
      ["mask", "Hides parts of an element with images or gradients, setting every mask property in one declaration."],
      ["mask-image", "Sets the images or gradients used as an element's mask layers."],
      ["mask-position", "Sets the position of each mask image."],
      ["mask-repeat", "Sets how each mask image repeats."],
      ["mask-size", "Sets the size of each mask image."],
    ] as const
  ).map(([name, summary]) =>
    (name === "mask" ? sh : prop)(name, PART, summary, {
      limitations: MASK_LIMITS,
      related: [...MASKS.filter((s) => s !== name), "webkit-mask"],
    }),
  ),
  nativeProp("mask-mode", "Sets whether a mask image uses its alpha channel or its luminance.", {
    values: [v("alpha", OK), v("luminance", OK), v("match-source", OK, "Uses alpha for CSS image sources.")],
    notes: ["A short list of modes repeats across the mask images."],
    related: ["mask", "mask-type"],
  }),
  nativeProp("mask-clip", "Sets the area a mask applies to.", {
    values: [v("border-box", OK), v("padding-box", OK), v("content-box", OK), v("no-clip", OK)],
    related: ["mask", "mask-origin"],
  }),
  nativeProp("mask-origin", "Sets the box mask images are positioned from.", {
    values: [v("border-box", OK), v("padding-box", OK), v("content-box", OK)],
    notes: ["On a CSS box, `fill-box`, `stroke-box` and `view-box` use the border box."],
    related: ["mask", "mask-clip"],
  }),
  nativeProp("mask-composite", "Combines each mask image with the layers below it.", {
    values: [v("add", OK), v("subtract", OK), v("intersect", OK), v("exclude", OK)],
    notes: [
      "`subtract` keeps the part of the upper mask outside the lower masks. `exclude` keeps both non-overlapping parts.",
    ],
    related: ["mask"],
  }),
  prop("mask-type", OK, "Sets whether an SVG `<mask>` element uses luminance or alpha.", {
    notes: ["Set `mask-type: alpha` on the SVG mask to use opacity, including opaque black.", SVG_STYLE_ONLY],
    related: ["mask-mode"],
  }),
  sh("mask-border", NO, "Uses an image as a mask for an element's border area.", {
    aliases: ["mask-border-source", "mask-border-slice"],
  }),
  prop("-webkit-mask", PART, "The `-webkit-` spellings of the mask properties.", {
    slug: "webkit-mask",
    notes: [
      "The unprefixed declaration wins when both occur in one block at the same importance.",
      "`-webkit-mask-composite` maps `source-over`, `source-out`, `source-in` and `xor` to `add`, `subtract`, `intersect` and `exclude`. Only a two-layer border ring accepts `destination-out`.",
    ],
    aliases: [
      "-webkit-mask-*",
      "-webkit-mask-image",
      "-webkit-mask-size",
      "-webkit-mask-source-type",
      "-webkit-mask-mode",
      "-webkit-mask-clip",
      "-webkit-mask-origin",
      "-webkit-mask-position",
      "-webkit-mask-repeat",
      "-webkit-mask-composite",
    ],
    related: ["mask", "mask-image"],
  }),
  prop("-webkit-box-reflect", NO, "Draws a reflection of an element next to it."),
  nativeProp("effect-quality", "Selects the quality tier of a shader on this element.", {
    skathiOnly: true,
    since: "0.7.0",
    values: [v("auto", OK), v("full", OK), v("reduced", OK), v("minimal", OK)],
    notes: [
      "The default `auto` follows pressure, power scheme and available battery information. The property applies to effects declaring `[SkQuality]`.",
      "See [adaptive effects](/guides/adaptive-effects/) for the tier policy and shader code.",
    ],
    related: ["shading", "media-currently-compute-pressure", "media-currently-power-scheme"],
  }),
  prop("--shading", OK, "Applies one of Skathi's GPU shading effects to an element.", {
    skathiOnly: true,
    notes: [
      "A custom property that browsers ignore.",
      "The effect applies only to the element that declares it. Its arguments can read inherited custom properties with `var()` and window values with `env()`.",
      "A [SkColors](/shaders/sk-colors/) argument takes one or more space-separated colours, as in `gradient(red #fff var(--accent))`. Each list holds up to its declared capacity of 1–16 stops, with up to 32 across the effect. Matching counts interpolate per channel. If the count changes, only that list switches at halfway.",
      "Use `--shading: var(--panel-shading)` to read the whole effect from a custom property. Changes to the property update the effect.",
      "`sk build` compiles the effects in `shaders/` and includes them in the app. `sk dev` recompiles them when a shader changes. If compilation fails, the running app keeps the previous effects.",
      'The first frame that draws an effect creates its pipelines. Set [`"effects.prewarm"`](/sk-config/#effects.prewarm) in sk.config.json to create them when the window opens.',
      "Build Windows effects on Windows for DXIL and DXBC, and Apple effects on a Mac with Xcode and the Metal Toolchain for metallib. Every target includes WGSL. For a cross-build, run `sk build --payload-only` for the target on a machine with its compiler, then pass the resulting `dist/<mode>/.sk/effects` directory to `sk build --prebuilt-effects <dir>` or `sk package --prebuilt-effects <dir>`.",
    ],
    animates: "interpolated",
    aliases: ["shading", "effects", "gpu effects"],
    related: ["filter", "effect-quality"],
  }),
]);

const transforms = section("Transforms", [
  nativeProp("transform", "Moves, rotates, scales or skews an element without changing the layout.", {
    notes: ["2D transforms are supported."],
    values: [
      v("translate()", OK),
      v("rotate()", OK),
      v("scale()", OK),
      v("skew()", OK),
      v("matrix()", OK),
      v("translate3d()", PART, "Applies the X and Y offsets. A nonzero Z offset emits an advisory."),
      v("scale3d()", PART, "Applies the X and Y scale factors. The Z factor has no effect."),
      v("translate() with a calc() mixing % and a length", NO, "Use a length or a percentage."),
      v("perspective()", PLAN),
      v("rotateX()", PLAN),
      v("rotateY()", PLAN),
      v("rotate3d()", PLAN),
      v("translateZ()", PLAN),
      v("matrix3d()", PLAN),
    ],
    animates: "interpolated",
    aliases: ["translate()", "rotate()", "scale()", "skew()", "matrix()", "3d transforms"],
    related: ["transform-origin", "translate", "rotate", "scale", "perspective"],
  }),
  prop("transform-origin", PART, "Sets the point a transform is applied around.", {
    notes: ["Lengths, percentages and keywords are supported."],
    limitations: ["A keyword with an offset and `calc()` are not supported."],
    related: ["transform"],
  }),
  prop(
    "perspective",
    PLAN,
    "Sets the distance between the viewer and the z=0 plane, giving 3D-transformed children depth.",
    {
      related: ["perspective-origin", "transform-style", "transform"],
    },
  ),
  prop("transform-style", PLAN, "Sets whether an element's children are positioned in 3D space or flattened.", {
    aliases: ["-webkit-transform-style"],
    related: ["perspective"],
  }),
  prop(
    "backface-visibility",
    PLAN,
    "Sets whether the back face of an element is visible when it is turned away from the viewer.",
    { related: ["transform-style"] },
  ),
  prop("perspective-origin", PLAN, "Sets the viewer's position for the `perspective` property.", {
    related: ["perspective"],
  }),
  nativeProp("translate", "Moves an element, independently of `transform`.", {
    since: "0.7.0",
    animates: "interpolated",
    limitations: ["X and Y apply. A nonzero Z offset produces an advisory."],
    related: ["transform", "rotate", "scale", "at-starting-style"],
  }),
  nativeProp("rotate", "Rotates an element, independently of `transform`.", {
    since: "0.7.0",
    animates: "interpolated",
    limitations: ["Supports rotation around the Z axis."],
    related: ["transform", "translate", "scale", "function-sibling-index"],
  }),
  nativeProp("scale", "Scales both axes together or separately using numbers or percentages.", {
    animates: "interpolated",
    notes: [
      "Applied after translation and rotation and before the transform list. A Z factor other than one produces an advisory.",
    ],
    related: ["transform", "translate", "rotate"],
  }),
  prop("zoom", OK, "Scales an element and its descendants during layout.", {
    notes: [
      "Use a number or a percentage. Nested values multiply. The default is 1.",
      "A zoomed box takes up its scaled size. Use `transform: scale()` to leave the surrounding layout in place.",
    ],
    related: ["transform"],
  }),
  prop("transform-box", OK, "Sets the reference box for percentage translations and `transform-origin`.", {
    notes: ["For CSS layout boxes, `fill-box` uses the content box. `stroke-box` and `view-box` use the border box."],
    related: ["transform-origin"],
  }),
  prop("offset-path", NO, "Sets a path for an element to follow, for motion along a path.", {
    aliases: ["motion path"],
  }),
]);

const transitions = section("Transitions and animations", [
  nativeSh(
    "transition",
    "Animates changes of property values over time, setting every transition property in one declaration.",
    {
      notes: ["Interrupted transitions retarget from the value on screen. With `spring()` they also keep its speed."],
      values: [
        v("composed with var()", OK, "The shorthand and longhands resolve custom properties on each element.", "0.6.0"),
      ],
      related: TRANSITIONS.filter((s) => s !== "transition"),
    },
  ),
  nativeProp("transition-property", "Sets which properties transition when their values change.", {
    notes: [
      "Name a registered property such as `--progress` or include it with `all`. Transition events report the property name and `getComputedStyle()` returns the current value.",
      "With `allow-discrete`, an unregistered custom property switches halfway through eased progress.",
    ],
    related: ["transition", "at-property", "transition-behavior"],
  }),
  nativeProp("transition-duration", "Sets how long a transition takes.", {
    related: ["transition"],
  }),
  nativeProp("transition-timing-function", "Sets the easing curve of a transition.", {
    related: ["transition", "easing-functions"],
  }),
  nativeProp("transition-delay", "Sets how long to wait before a transition starts.", {
    values: [v("negative values", OK, "The transition starts part-way through.", "0.3.0")],
    related: ["transition", "animation-delay"],
  }),
  nativeProp("transition-behavior", "Sets whether properties with discrete values, such as `display`, transition.", {
    since: "0.7.0",
    values: [v("normal", OK), v("allow-discrete", OK)],
    notes: [
      "The keyword also works in each entry of the `transition` shorthand. Overflow values switch halfway through eased progress. Display and content visibility keep content visible through exit transitions.",
    ],
    limitations: [
      "Discrete transitions cover `display`, `content-visibility`, keyword `cursor`, `flex-flow`, and `overflow`.",
    ],
    related: ["transition", "display", "content-visibility", "cursor", "flex-flow", "overflow", "at-starting-style"],
  }),
  nativeProp(
    "interpolate-size",
    "Lets sizes animate to and from intrinsic keywords such as `auto`, `min-content` and `fit-content`.",
    {
      since: "0.4.0",
      notes: [
        "Inherited: set `interpolate-size: allow-keywords` on `:root` and `height: auto` transitions, in `@keyframes` and in `element.animate()`, as if it were `calc-size(auto, size)`.",
        "Under `numeric-only`, the initial value, a keyword snaps.",
      ],
      limitations: [
        "Only `auto` interpolates: `min-content`, `max-content` and `fit-content` are not sizes Skathi applies.",
      ],
      related: ["function-calc-size", "transition", "height"],
    },
  ),
  nativeProp("layout-transition", "Moves an element to the box a new layout gives it, instead of putting it there.", {
    since: "0.15.0",
    skathiOnly: true,
    values: [
      v("none", OK, "The initial value: the element is drawn where layout puts it."),
      v(
        "<time> <timing-function>? <delay>?",
        OK,
        "How the element gets there, as in `transition`: `300ms`, `300ms ease-out`, `400ms spring(0.3) 50ms`. The timing function is `ease` when left out. `spring(<mass> <stiffness> <damping>)` needs no time.",
      ),
    ],
    notes: [
      "Not inherited. Layout is final at once and siblings do not reflow while the element moves: only the drawing is on its way, so a move costs no style or layout work per frame.",
      "Works for whatever moves the box: a keyed `v-for` or `each` that reorders, an item added or removed before it, a changed flex, grid or block layout, and another parent in the same update.",
      "A change during a move goes on from where the element is drawn, and `spring()` keeps its speed.",
      "A new size changes the box without stretching it: borders, radii, shadows and the clip follow the size on screen, while the content is already laid out for the final one.",
      "Scrolling is not a move, and an ancestor that moves takes the element along. A nested element with its own `layout-transition` moves relative to that ancestor.",
      "`getBoundingClientRect()` and hit testing report what is drawn, as they do for a `transform`. `offsetLeft`, `offsetWidth`, `clientWidth` and `ResizeObserver` report the layout.",
    ],
    limitations: [
      "An element that appears has no box to come from and does not move, also after `display: none`. One that is removed goes at once.",
      "Text and inline boxes inside a line do not move on their own; put the declaration on a block, flex item or grid item.",
      "It starts no transition events.",
    ],
    aliases: ["FLIP", "layout animation", "list reorder animation", "TransitionGroup move", "animate:flip"],
    related: ["transition", "function-spring", "feature-view-transitions", "transform"],
  }),
  nativeSh(
    "animation",
    "Runs `@keyframes` animations on an element, setting every animation property in one declaration.",
    {
      notes: ["Per-property keyframe timelines, every fill mode, direction and play state are supported."],
      related: [...ANIMATIONS.filter((s) => s !== "animation"), "at-keyframes"],
    },
  ),
  ...(
    [
      ["animation-name", "Sets the `@keyframes` rules an element runs."],
      ["animation-duration", "Sets how long one cycle of an animation takes."],
      ["animation-timing-function", "Sets the easing curve of an animation."],
      ["animation-iteration-count", "Sets how many times an animation repeats."],
      ["animation-direction", "Sets whether an animation runs forwards, backwards or alternates."],
      ["animation-fill-mode", "Sets which styles an animation applies before it starts and after it ends."],
      ["animation-play-state", "Pauses or resumes an animation."],
    ] as const
  ).map(([name, summary]) =>
    prop(name, OK, summary, {
      aliases: [`-webkit-${name}`],
      related: name === "animation-timing-function" ? ["animation", "easing-functions"] : ["animation"],
    }),
  ),
  nativeProp("animation-delay", "Sets how long to wait before an animation starts.", {
    values: [v("negative values", OK, "The animation starts part-way through.", "0.3.0")],
    related: ["animation", "transition-delay"],
  }),
  nativeProp("animation-timeline", "Drives an animation from a scroll or view timeline instead of time.", {
    since: "0.15.0",
    values: [
      v("auto, none", OK),
      v("scroll()", OK, "A scroll container's position: `root`, `nearest` or `self`, and an axis."),
      v("view()", OK, "The element's way through its scroll container: an axis, and one or two insets."),
      v("--name", OK, "A timeline another element names with `scroll-timeline` or `view-timeline`."),
    ],
    notes: [
      "Each frame draws the values of the scroll position it draws, for the wheel, a touchpad, the scrollbar, the keyboard and scripts.",
      "Animating `transform` or `opacity` this way costs no style or layout work, and a page at rest draws no frames.",
      "The `animation` shorthand resets it to `auto`, so declare it after the shorthand.",
    ],
    limitations: ["A box with `overflow: hidden` does not scroll, so its timeline is inactive."],
    aliases: ["scroll-driven animations", "scroll timeline", "view timeline", "scroll()", "view()"],
    related: ["animation-range", "scroll-timeline", "view-timeline", "timeline-scope", "at-keyframes"],
  }),
  nativeSh("animation-range", "Sets where on its timeline a scroll-driven animation starts and ends.", {
    since: "0.15.0",
    values: [
      v("normal", OK),
      v("lengths and percentages", OK, "Measured from the start of the timeline."),
      v("cover, contain, entry, exit, entry-crossing, exit-crossing, scroll", OK, "A part of a view timeline."),
    ],
    notes: ["`@keyframes` selectors take the same names, as in `entry 0%`."],
    aliases: ["animation-range-start", "animation-range-end"],
    related: ["animation-timeline", "at-keyframes"],
  }),
  nativeSh("scroll-timeline", "Names a scroll container's position as a timeline for animations.", {
    since: "0.15.0",
    notes: ["Takes a `--name` and an axis: `block` (the default), `inline`, `x` or `y`."],
    aliases: ["scroll-timeline-name", "scroll-timeline-axis"],
    related: ["animation-timeline", "view-timeline", "timeline-scope"],
  }),
  nativeSh("view-timeline", "Names an element's way through its scroll container as a timeline for animations.", {
    since: "0.15.0",
    notes: ["Takes a `--name`, an axis and one or two insets, which `view-timeline-inset` sets on their own."],
    aliases: ["view-timeline-name", "view-timeline-axis", "view-timeline-inset"],
    related: ["animation-timeline", "scroll-timeline", "timeline-scope"],
  }),
  nativeProp("timeline-scope", "Sets which timeline names of its descendants an element looks up for its subtree.", {
    since: "0.15.0",
    values: [v("none, all, --name", OK)],
    related: ["scroll-timeline", "view-timeline", "animation-timeline"],
  }),
  prop(
    "animation-composition",
    NO,
    "Sets how an animation's values combine with the underlying value and other animations.",
    { related: ["animation"] },
  ),
  feat("easing-functions", "Easing functions", OK, "Curves that set how an animated value progresses over time.", {
    values: [
      v("keywords (ease, linear, ease-in, …)", OK),
      v("cubic-bezier()", OK),
      v("steps()", OK),
      v("spring()", OK, "A damped spring that keeps its speed when it is interrupted; see `spring()`.", "0.15.0"),
      v("linear(…)", NO),
    ],
    aliases: ["cubic-bezier()", "steps()", "linear()", "ease", "ease-in-out", "timing function"],
    related: ["function-spring", "transition-timing-function", "animation-timing-function"],
  }),
  fn("spring()", OK, "Moves a value like a damped spring, which keeps its speed when the target changes.", {
    since: "0.15.0",
    skathiOnly: true,
    notes: [
      "`spring()` arrives without passing the target. `spring(0.3)` takes a bounce, from 0 to below 1. `spring(1 170 26)` takes a mass, a stiffness and a damping, and the duration follows from them.",
      "With no argument or a bounce, the declared duration is the perceived one: the value is about there after it, and the rest is settling. The transition ends, and fires `transitionend`, when what is left cannot be seen: a tenth of a device pixel for a length.",
      "A transition with a `spring()` that is interrupted continues from the value on screen at the speed it has, for each property and each part of it: `x` and `y` of a transform, the channels of a colour, every length of a shadow.",
      "Works wherever a timing function does: `transition`, `animation`, `@keyframes` and `element.animate()`.",
    ],
    aliases: ["spring animation", "bounce", "stiffness", "damping"],
    related: ["easing-functions", "transition", "transition-timing-function", "animation-timing-function"],
  }),
  feat(
    "feature-web-animations",
    "Web Animations (`element.animate()`)",
    OK,
    "Runs keyframe animations from script with `element.animate()`.",
    {
      notes: ["Animates the same properties as `@keyframes`."],
      aliases: ["element.animate()", "waapi", "web animations api"],
      related: ["at-keyframes", "animation"],
    },
  ),
  feat(
    "feature-view-transitions",
    "View transitions",
    PART,
    "Animates between two states of a document by snapshotting the old and new views (`document.startViewTransition()`).",
    {
      limitations: ["Same-document view transitions only; `@view-transition` (cross-document) is not supported."],
      aliases: ["startViewTransition", "view-transition"],
      related: ["view-transition-name", "pseudo-view-transition", "at-view-transition"],
    },
  ),
  prop("view-transition-name", PART, "Gives an element its own snapshot group in a view transition.", {
    limitations: ["Same-document view transitions only."],
    related: ["feature-view-transitions", "pseudo-view-transition", "view-transition-class"],
  }),
  prop(
    "view-transition-class",
    PART,
    "Gives an element's view transition group one or more class names, so one `::view-transition-group(*.name)` rule styles them all.",
    {
      limitations: ["Same-document view transitions only."],
      related: ["view-transition-name", "pseudo-view-transition"],
    },
  ),
  pc(":active-view-transition", OK, "Matches the root element while a view transition is running.", {
    related: ["pseudo-active-view-transition-type", "feature-view-transitions"],
  }),
  pc(
    ":active-view-transition-type()",
    OK,
    "Matches the root element while a view transition of one of the given types is running.",
    {
      notes: ["The types come from `document.startViewTransition({ update, types })`."],
      related: ["pseudo-active-view-transition", "feature-view-transitions"],
    },
  ),
  pe(
    "::view-transition",
    PART,
    "The pseudo-element tree a view transition renders: groups, image pairs and old and new snapshots.",
    {
      limitations: ["Same-document view transitions only."],
      aliases: [
        "::view-transition-*",
        "::view-transition-group()",
        "::view-transition-image-pair()",
        "::view-transition-old()",
        "::view-transition-new()",
      ],
      related: ["feature-view-transitions", "view-transition-name"],
    },
  ),
  at("@view-transition", NO, "Opts a document into view transitions on navigation between documents.", {
    related: ["feature-view-transitions"],
  }),
]);

const scrolling = section("Scrolling", [
  nativeProp("scrollbar-width", "Sets the thickness of an element's scrollbars, or hides them.", {
    values: [v("auto", OK), v("thin", OK), v("none", OK)],
    related: ["scrollbar-color", "overflow"],
  }),
  nativeProp("scrollbar-color", "Sets the colors of an element's scrollbar thumb and track.", {
    related: ["scrollbar-width"],
  }),
  prop("scrollbar-gutter", OK, "Reserves space for a scrollbar so the layout does not shift when it appears.", {
    notes: [
      "`stable` reserves the track width even before the box overflows. Add `both-edges` for equal space on both sides. `scrollbar-width: none` reserves no space.",
    ],
    related: ["scrollbar-width"],
  }),
  pe("::-webkit-scrollbar", NO, "Styles a scrollbar and its parts in WebKit and Blink browsers.", {
    workaround: "Use `scrollbar-width` and `scrollbar-color`.",
    aliases: [
      "::-webkit-scrollbar-thumb",
      "::-webkit-scrollbar-track",
      "::-webkit-scrollbar-button",
      "::-webkit-scrollbar-corner",
      "::-webkit-scrollbar-track-piece",
    ],
    related: ["scrollbar-width", "scrollbar-color"],
  }),
  nativeSh(
    "overscroll-behavior",
    "Sets what happens when scrolling reaches the edge of a scroll container: chain to the parent, bounce, or stop.",
    {
      values: [v("auto", OK), v("contain", OK), v("none", OK)],
      aliases: [
        "overscroll-behavior-x",
        "overscroll-behavior-y",
        "overscroll-behavior-inline",
        "overscroll-behavior-block",
      ],
    },
  ),
  nativeProp("scroll-behavior", "Sets whether programmatic and navigation scrolling is instant or smooth.", {
    values: [v("smooth", OK)],
  }),
  nativeProp("scroll-snap-type", "Makes a scroll container snap to positions on its children.", {
    since: "0.4.0",
    values: [
      v("x, y, block, inline, both", OK),
      v("mandatory", OK),
      v("proximity", OK, "Snaps within a third of the snapport of a snap position."),
    ],
    notes: [
      "Wheel, touchpad and touch scrolling snap once the gesture and its momentum stop; a notched wheel moves at least to the next snap position.",
      "A scrollbar drag or track click snaps on release.",
      "Arrow keys, Page Up, Page Down and Space scroll the focused element's scroll container to a snap position in that direction; Home and End to the nearest one at the edge.",
      "`scrollTo()`, `scrollBy()`, `scrollIntoView()` and writes to `scrollTop` and `scrollLeft` land on a snap position, gliding there when smooth.",
      "After a layout change, such as a resize or new content, the container goes back to the element it was snapped to.",
    ],
    limitations: [
      "With `both`, each axis picks its snap position on its own, so the two can come from different elements.",
      "The `scrollsnapchange` and `scrollsnapchanging` events are not fired.",
    ],
    related: ["scroll-snap-align", "scroll-snap-stop", "scroll-padding", "scroll-margin"],
  }),
  nativeProp("scroll-snap-align", "Sets the snap position of an element inside a snapping scroll container.", {
    since: "0.4.0",
    values: [v("none, start, end, center", OK)],
    notes: ["The two-value form is block (y) then inline (x)."],
    related: ["scroll-snap-type", "scroll-snap-stop"],
  }),
  nativeProp(
    "scroll-snap-stop",
    "Sets whether a snapping scroll container may scroll past an element's snap position.",
    {
      since: "0.4.0",
      values: [v("normal", OK), v("always", OK)],
      notes: [
        "`always` stops wheel, touchpad, arrow-key and paging scrolls; Home, End, scrollbar drags and scripts pass it.",
      ],
      related: ["scroll-snap-type", "scroll-snap-align"],
    },
  ),
  nativeSh("scroll-padding", "Sets the inset of a scroll container's snap and scroll-into-view area.", {
    since: "0.4.0",
    notes: ["Shrinks the area snap positions and `scrollIntoView()` align to. `auto` is 0."],
    aliases: ["scroll-padding-*", "scroll-padding-top", "scroll-padding-inline", "scroll-padding-block"],
    related: ["scroll-margin", "scroll-snap-type"],
  }),
  nativeSh("scroll-margin", "Sets the outset of an element's snap and scroll-into-view area.", {
    since: "0.4.0",
    notes: ["Grows the box snap positions and `scrollIntoView()` align."],
    aliases: ["scroll-margin-*", "scroll-margin-top", "scroll-margin-inline", "scroll-margin-block"],
    related: ["scroll-padding", "scroll-snap-align"],
  }),
]);

const hapticCss = { since: "0.6.0", skathiOnly: true, platforms: { windows: OK, macos: OK, linux: NO } } as const;
const penCss = { ...hapticCss, platforms: { windows: OK, macos: NO, linux: NO } } as const;
const interaction = section("Interaction", [
  nativeSh("haptic", "Binds a gesture to tactile feedback on a pointing device.", {
    ...hapticCss,
    notes: [
      "`haptic: press tick .4` sets the trigger, effect and intensity. Separate multiple bindings with commas. Theme variables can supply an effect and strength together.",
      "The closest styled control handles the interaction, including a click on a child icon. Use `none` to silence a binding. Explicitly setting `haptic: none` suppresses ancestor bindings for this subtree.",
    ],
    related: [
      "haptic-trigger",
      "haptic-effect",
      "haptic-intensity",
      "haptic-target",
      "haptic-min-interval",
      "at-haptic-pattern",
    ],
  }),
  nativeProp("haptic-trigger", "Chooses the interaction that requests feedback.", {
    ...hapticCss,
    notes: [
      "press fires on primary pointer down. activate fires after an uncancelled activation, including Enter or Space on a native button. hover fires on entry.",
      "change follows a committed checkbox, radio, select or range value. step follows a change to a discrete range value. A boundary binding takes precedence at either reachable end.",
      "snap follows a new native scroll-snap destination reached by user input. A custom guide or drag control signals its own transition with appHaptics.trigger(element, 'snap', pointerId).",
    ],
  }),
  nativeProp("haptic-effect", "Selects tick, hint, align, edge, success, error, none or a named pattern.", {
    ...hapticCss,
    notes: [
      "Lists pair by trigger position. A shorter list repeats. If an event appears twice, its last binding wins.",
      "tick prefers a step waveform, hint prefers hover, align prefers alignment and edge prefers a collision. Compatible devices can use a basic pulse as fallback.",
    ],
  }),
  prop("haptic-intensity", PART, "Sets a strength between zero and one.", {
    ...hapticCss,
    platforms: { windows: PART, macos: PART, linux: NO },
    notes: [
      "Zero silences feedback on every device. Windows applies positive values on controllers that support intensity. Other controllers use their normal strength.",
    ],
  }),
  nativeProp("haptic-target", "Routes feedback to auto, mouse or pen.", {
    ...hapticCss,
    notes: [
      "auto follows the interaction. For keyboard activation the platform selects the current device. mouse includes touchpads.",
    ],
  }),
  nativeProp("haptic-min-interval", "Spaces repeated requests from the same gesture, element and target.", {
    ...hapticCss,
    notes: [
      "Defaults to 0ms. The interval applies to the entire sequence and leaves the timing between its pulses intact.",
    ],
  }),
  nativeProp("haptic-sharpness", "Stores a waveform sharpness hint between zero and one.", {
    ...hapticCss,
    platforms: { windows: PART, macos: PART, linux: NO },
    limitations: [
      "AppKit and Windows SimpleHapticsController use preset waveforms. Their public pointing-device APIs expose no sharpness adjustment.",
    ],
  }),
  nativeProp("haptic-texture", "Plays an advertised pen texture during contact.", {
    ...penCss,
    notes: [
      "Use ink, pencil, brush or eraser. The texture stops on lift, exit, cancellation or focus loss. none disables it.",
    ],
  }),
  prop("haptic-texture-intensity", PART, "Sets the strength of a continuous pen texture.", {
    ...penCss,
    platforms: { windows: PART, macos: NO, linux: NO },
    notes: ["Defaults to one. Zero is silent. Positive values scale on pens with adjustable intensity."],
  }),
  nativeProp("cursor", "Sets the mouse cursor shown over an element.", {
    notes: ["Native cursors are used."],
    values: [
      v(
        "help, progress, wait, move, all-scroll",
        PART,
        "The system cursor on Windows and Linux; macOS has no public cursor for them and shows the arrow.",
        "0.4.0",
      ),
      v("cell", OK, "The system `cell` cursor on Linux, the crosshair on Windows and macOS.", "0.4.0"),
      v("no-drop", OK, "The system cursor on Linux, `not-allowed`'s on Windows and macOS.", "0.4.0"),
      v("zoom-in, zoom-out", PART, "The system cursor on Linux; Windows and macOS show the arrow.", "0.4.0"),
      v("none", PART, "Hides the cursor on Windows; macOS and Linux show the arrow.", "0.4.0"),
      v(
        "grab, grabbing, copy, context-menu",
        PART,
        "Windows has no system cursor for these and shows the arrow; macOS and Linux show theirs.",
      ),
      v("url()", PART, "The image is not loaded: the first fallback keyword shows."),
    ],
  }),
  nativeProp("pointer-events", "Sets whether an element can be the target of pointer events.", {
    values: [v("auto", OK), v("none", OK)],
  }),
  nativeProp("user-select", "Sets whether the user can select an element's text.", {
    values: [v("contain", PART, "Behaves as `text`.")],
  }),
  prop(
    "touch-action",
    PART,
    "Sets which touch gestures, such as panning or pinch-zoom, the browser handles on an element.",
    {
      limitations: [
        "Touch input reaches the host on Windows and on Linux under Wayland; macOS has no touch input, and the trackpad and the wheel ignore `touch-action`.",
        "There is no double-tap zoom, so `manipulation` behaves as `auto`.",
        "It applies to non-replaced inline elements too, which the spec leaves out.",
      ],
    },
  ),
  nativeProp("appearance", "Sets whether a form control is drawn with its native look.", {
    notes: ["`none` strips a form control's native look."],
  }),
  prop("accent-color", PART, "Sets the accent color of form controls, such as the filled part of a range input.", {
    limitations: ["Range inputs, checkboxes and radio buttons read it; other controls keep their default color."],
  }),
  nativeProp(
    "caret-color",
    "Sets the insertion caret color in inputs, textareas and editors. `auto` uses the text color.",
    { related: ["caret-shape"] },
  ),
  prop("caret-shape", NO, "Sets the shape of the text insertion caret: bar, block or underscore.", {
    related: ["caret-color"],
  }),
  nativeProp("resize", "Accepts `none`. Native boxes have no resize handle.", {
    values: [v("none", OK, "Boxes have no resize handle."), v("horizontal, vertical or both", NO)],
    workaround: "Build a drag handle with pointer events.",
  }),
  nativeProp("field-sizing", "Lets text inputs, textareas, and closed selects size to their content.", {
    since: "0.7.0",
    values: [v("fixed", OK), v("content", OK)],
    notes: [
      "Empty text fields use their placeholder or caret width. Textareas can grow vertically after wrapping. A select measures the selected option label and its control padding.",
    ],
    limitations: [
      "Applies to text-entry inputs, textareas, and the closed select control. Other input types keep their existing sizing.",
    ],
    related: ["width", "height", "min-width", "max-width", "min-height", "max-height"],
  }),
  prop("interactivity", NO, "Makes an element and its subtree inert."),
  nativeProp("app-region", "Marks an element as a region that drags the window, as in an installed web app.", {
    values: [v("drag", OK), v("no-drag", OK), v("move", OK, "Same as `drag`."), v("none", OK, "Same as `no-drag`.")],
    notes: [
      "`app-region: drag` drags the window, as in an installed web app.",
      "`window-drag` is read as the same property.",
      'On Windows, the OS moves the window. On macOS and Linux, the host does, in the main window and in a popout with `chrome="hidden"`.',
    ],
    platformSince: { macos: "0.3.0" },
    aliases: ["window-drag", "drag region", "titlebar"],
    related: ["window-control"],
  }),
  prop("--window-control", OK, "Turns an element into a window button: `minimize`, `maximize` or `close`.", {
    skathiOnly: true,
    values: [v("minimize", OK), v("maximize", OK), v("close", OK)],
    notes: [
      "On Windows, the OS performs the action. On macOS and Linux, the host performs it when the mouse button is released.",
      "In the main window, `close` dispatches `close-requested`, `beforeunload` and `pagehide`, as the OS close button does.",
    ],
    platformSince: { macos: "0.3.0" },
    aliases: ["window buttons", "titlebar buttons"],
    related: ["app-region"],
  }),
]);

const svgSection = section("SVG properties in CSS", [
  nativeProp("fill", "Sets the paint used to fill an SVG shape or text.", {
    notes: ["Colors and `none` are supported."],
    limitations: [
      "A `url(#…)` paint server from a CSS rule draws in `currentColor`.",
      "Not applied from a `:hover`, `:focus`, `:active` or ancestor-state rule, with an advisory; toggle a class, or use `fill: currentColor` and change `color` in the state rule.",
    ],
    animates: "interpolated",
    related: ["stroke", "fill-opacity", "fill-rule"],
  }),
  nativeProp("stroke", "Sets the paint used to outline an SVG shape or text.", {
    notes: ["Colors and `none` are supported."],
    limitations: [
      "A `url(#…)` paint server from a CSS rule draws in `currentColor`.",
      "Not applied from a `:hover`, `:focus`, `:active` or ancestor-state rule, with an advisory; toggle a class, or use `stroke: currentColor` and change `color` in the state rule.",
    ],
    animates: "interpolated",
    related: ["fill", "stroke-width", "stroke-opacity"],
  }),
  ...(
    [
      ["stroke-width", "Sets the width of an SVG shape's outline."],
      ["stroke-linecap", "Sets the shape drawn at the ends of open SVG paths."],
      ["stroke-linejoin", "Sets the shape drawn where two segments of an SVG outline meet."],
      ["stroke-miterlimit", "Sets the limit on the length of a mitered join before it is beveled."],
      ["stroke-dasharray", "Sets the pattern of dashes and gaps of an SVG outline."],
      ["stroke-dashoffset", "Sets where the dash pattern of an SVG outline starts."],
      ["fill-opacity", "Sets the opacity of an SVG shape's fill."],
      ["stroke-opacity", "Sets the opacity of an SVG shape's outline."],
      ["fill-rule", "Sets which parts of a self-intersecting SVG shape are inside and filled."],
      [
        "shape-rendering",
        "Hints the trade-off between speed, crisp edges and geometric precision when rendering SVG shapes.",
      ],
    ] as const
  ).map(([name, summary]) =>
    prop(name, OK, summary, {
      limitations: [SVG_STATE_LIMIT],
      related: [name.startsWith("fill") ? "fill" : name === "shape-rendering" ? "fill" : "stroke"],
    }),
  ),
  ...(
    [
      ["stop-color", "Sets the color of an SVG gradient stop."],
      ["stop-opacity", "Sets the opacity of an SVG gradient stop."],
      ["x", "Sets the x coordinate of an SVG element."],
      ["y", "Sets the y coordinate of an SVG element."],
      ["cx", "Sets the x coordinate of the center of an SVG circle or ellipse."],
      ["cy", "Sets the y coordinate of the center of an SVG circle or ellipse."],
      ["r", "Sets the radius of an SVG circle."],
      ["rx", "Sets the horizontal radius of an SVG ellipse or rounded rectangle."],
      ["ry", "Sets the vertical radius of an SVG ellipse or rounded rectangle."],
    ] as const
  ).map(([name, summary]) => prop(name, OK, summary, { since: "0.6.0", limitations: [SVG_STATE_LIMIT] })),
  ...(
    [
      ["clip-rule", "Sets which parts of a self-intersecting SVG clip path are inside."],
      ["flood-color", "Sets the color of the SVG `<feFlood>` and `<feDropShadow>` filter primitives."],
      ["lighting-color", "Sets the light color of SVG lighting filter primitives."],
      ["paint-order", "Sets the order the fill, stroke and markers of SVG shapes and text are painted in."],
      ["text-anchor", "Aligns SVG text to its start, middle or end point."],
      ["dominant-baseline", "Sets the baseline used to align SVG text."],
    ] as const
  ).map(([name, summary]) =>
    prop(name, PART, summary, {
      notes: [SVG_STYLE_ONLY, `The SVG presentation attribute \`${name}\` also works.`],
    }),
  ),
  sh("marker", PART, "Sets the markers drawn at the vertices of SVG paths, lines and polygons.", {
    notes: [SVG_STYLE_ONLY],
    workaround: "For presentation attributes, use `marker-start`, `marker-mid` and `marker-end` on the path.",
    aliases: ["marker-*", "marker-start", "marker-mid", "marker-end"],
  }),
  prop("d", NO, "Sets the path data of an SVG `<path>`.", {
    workaround: 'Set the SVG attribute with path data, such as `d="M0 0L10 10"`.',
  }),
  prop("vector-effect", NO, "Sets how an SVG element's stroke reacts to transforms.", {
    limitations: ["The stroke scales with the shape even when `non-scaling-stroke` is set as an SVG attribute."],
  }),
]);

const containment = section("Containment and hints", [
  prop("contain", PART, "Isolates an element's layout, paint or size from the rest of the page, for performance.", {
    values: [
      v("layout", OK, "Contains `position: fixed` descendants."),
      v("paint", OK, "Clips."),
      v("content", OK, "Clips."),
      v("strict", OK, "Clips, and sizes the box as if it were empty.", "0.4.0"),
      v("size", OK, "Sizes the box as if it were empty on both axes.", "0.4.0"),
      v("inline-size", OK, "Sizes the box's width as if it were empty.", "0.4.0"),
    ],
    notes: [
      "Size containment sizes the box from its own `width`, `height`, `min-*` and `max-*`, its padding and border, and what its parent gives it (a stretched block or a flex item that grows), never from its content.",
    ],
    limitations: ["`getComputedStyle()` reads `contain` as `none`."],
    related: ["content-visibility", "container-type"],
  }),
  nativeProp("will-change", "Hints which properties of an element are expected to change.", {
    notes: [
      "`transform` (or `translate`, `scale`, `rotate`) makes the text of the element and its descendants move as one layer: under a moving translation it is resampled between pixels and keeps its place against the box, instead of stepping by whole device pixels down and by subpixel steps across. Once the transform has been still for 200 ms the text is drawn sharp at its new place.",
      "`transform` (or `translate`, `scale`, `rotate`) also makes the element contain its `position: fixed` descendants.",
      "Every other value is a hint and changes nothing.",
    ],
  }),
  nativeProp("container-type", "Makes an element a query container that `@container` rules can test.", {
    since: "0.4.0",
    values: [
      v("normal", OK, "Not a size container; still a style container."),
      v("inline-size", OK, "Queries on the width, with inline-size containment."),
      v("size", OK, "Queries on both axes, with size containment."),
      v("scroll-state", NO, "Prints an advisory; the element is not a query container."),
    ],
    notes: [
      "The element gets size containment on the queried axes, so its size there does not depend on its content: give a `size` container a height, and an `inline-size` container in a shrink-to-fit place (a flex item that does not grow, an absolutely positioned box) a width.",
      "A container whose size changes restyles the elements that queried it and lays them out again in the same frame, before `ResizeObserver` callbacks and paint.",
    ],
    limitations: ["Layout containment is not applied: a container still has a baseline and floats can cross it."],
    related: ["container-name", "container", "at-container", "unit-container"],
  }),
  nativeProp("container-name", "Names a query container for `@container` rules.", {
    since: "0.4.0",
    notes: ["A list of names; `@container <name>` picks the nearest ancestor that has the name."],
    related: ["container-type", "container", "at-container"],
  }),
  nativeSh("container", "Sets `container-name` and `container-type` in one declaration.", {
    since: "0.4.0",
    related: ["container-type", "container-name", "at-container"],
  }),
  nativeProp("content-visibility", "Lets an element skip drawing and measuring its content.", {
    since: "0.7.0",
    values: [v("visible", OK), v("hidden", OK), v("auto", NO)],
    notes: ["Hidden ordinary boxes keep their own background and borders while omitting their content."],
    limitations: [
      "Automatic skipping and the native contents of replaced elements and dedicated controls are unsupported.",
    ],
    related: ["contain-intrinsic-size", "contain", "transition-behavior"],
  }),
  sh(
    "contain-intrinsic-size",
    NO,
    "Sets the size used for an element whose size is contained, such as one skipped by `content-visibility`.",
    { related: ["content-visibility"] },
  ),
]);

const generated = section("Generated content and lists", [
  pe("::before", OK, "Creates a pseudo-element as the first child of an element, rendered from `content`.", {
    notes: ['A string `content` is supported, including `content: ""` boxes.'],
    values: [v(":hover / :focus-visible before ::before", OK, "Matches the originating element or an ancestor.")],
    related: ["pseudo-after", "content"],
  }),
  pe("::after", OK, "Creates a pseudo-element as the last child of an element, rendered from `content`.", {
    notes: ['A string `content` is supported, including `content: ""` boxes.'],
    values: [v(":hover / :focus-visible before ::after", OK, "Matches the originating element or an ancestor.")],
    related: ["pseudo-before", "content"],
  }),
  nativeProp("content", "Sets the content of `::before` and `::after` pseudo-elements.", {
    values: [
      v("a string", OK),
      v("attr()", NO, "Render the value as a real element."),
      v("counter()", NO, "Render the value as a real element."),
      v("url()", NO, "Render the value as a real element."),
      v("open-quote", NO, "Render the value as a real element."),
    ],
    limitations: ["Only a string `content` is supported."],
    related: ["pseudo-before", "pseudo-after"],
  }),
  prop("counter-reset", NO, "Creates or resets CSS counters.", { related: ["counter-increment", "counter-set"] }),
  prop("counter-increment", NO, "Increments CSS counters.", { related: ["counter-reset", "counter-set"] }),
  prop("counter-set", NO, "Sets CSS counters to a value.", { related: ["counter-reset", "counter-increment"] }),
  nativeProp("list-style-type", "Sets the marker of a list item, such as a disc or a number.", {
    values: [
      v("disc", OK),
      v("circle", OK),
      v("square", OK),
      v("decimal", OK),
      v("decimal-leading-zero", OK),
      v("alphabetic (lower-alpha, upper-alpha, …)", OK),
      v("roman (lower-roman, upper-roman)", OK),
      v("none", OK),
      v("a string", NO, 'Use `::before { content: "…" }`.'),
    ],
    limitations: ["Markers are drawn on `<li>` only."],
    related: ["list-style", "list-style-position", "list-style-image", "pseudo-marker"],
  }),
  nativeProp("list-style-position", "Sets whether a list item's marker sits inside or outside its box.", {
    related: ["list-style", "list-style-type"],
  }),
  nativeSh("list-style", "Sets a list item's marker type, position and image in one declaration.", {
    related: ["list-style-type", "list-style-position", "list-style-image"],
  }),
  nativeProp("list-style-image", "Accepts `none`. List markers use the shape or numbering from `list-style-type`.", {
    values: [
      v("none", OK, "The marker comes from `list-style-type`."),
      v("<image>", NO, "Marker images are not drawn."),
    ],
    workaround: 'Use `::before { content: "…" }`.',
    related: ["list-style-type"],
  }),
  pe("::marker", PART, "Styles the text of the list marker on a li element.", {
    related: ["list-style-type", "pseudo-before"],
  }),
  pe("::details-content", OK, "Styles the contents of open details outside its first summary."),
  nativeProp("object-fit", "Sets how an image or video is resized to fit its box.", { related: ["object-position"] }),
  nativeProp("object-position", "Sets where an image or video sits inside its box.", { related: ["object-fit"] }),
  nativeProp("image-rendering", "Sets the scaling algorithm used for images, such as smooth or pixelated.", {
    values: [
      v("auto", OK, "Bounded Catmull–Rom for enlargement on native surfaces."),
      v("pixelated", OK, "Nearest-neighbour on native surfaces and on a `<canvas>`."),
    ],
    notes: [
      "Native surfaces use bounded Catmull–Rom for enlargement with `auto` and nearest-neighbour with `pixelated`.",
      "A `<canvas>` is scaled with bilinear filtering, and with nearest-neighbour under `pixelated`.",
      "A stylesheet inside an SVG can set `image-rendering: pixelated` on an SVG `<image>`.",
    ],
    limitations: ["App stylesheets cannot change the sampling of an `<img>`."],
  }),
  prop("image-orientation", NO, "Sets whether an image is rotated according to its EXIF orientation."),
]);

const selectors = section("Selectors", [
  sel("selector-type", "Type selector", OK, "Matches elements by tag name, such as `p` or `button`.", {
    aliases: ["element selector", "tag selector"],
  }),
  sel("selector-class", "Class selector", OK, "Matches elements by class, such as `.card`."),
  sel("selector-id", "ID selector", OK, "Matches the element with a given `id`, such as `#main`."),
  sel("selector-universal", "Universal selector (`*`)", OK, "Matches elements of any type.", { aliases: ["*"] }),
  sel(
    "selector-attribute",
    "Attribute selectors",
    OK,
    'Match elements by the presence or value of an attribute, such as `[type="checkbox"]`.',
    {
      notes: ["Every operator and the `i` flag are supported."],
      aliases: [
        "[attr]",
        "[attr=value]",
        "[attr^=value]",
        "[attr$=value]",
        "[attr*=value]",
        "[attr~=value]",
        "[attr|=value]",
      ],
    },
  ),
  sel(
    "selector-descendant",
    "Descendant combinator",
    OK,
    "Matches elements nested anywhere inside another, written as a space.",
    { related: ["selector-child"] },
  ),
  sel("selector-child", "Child combinator (`>`)", OK, "Matches elements that are direct children of another.", {
    aliases: [">"],
    related: ["selector-descendant"],
  }),
  sel(
    "selector-next-sibling",
    "Next-sibling combinator (`+`)",
    OK,
    "Matches an element that directly follows another sibling.",
    { aliases: ["+", "adjacent sibling"], related: ["selector-subsequent-sibling"] },
  ),
  sel(
    "selector-subsequent-sibling",
    "Subsequent-sibling combinator (`~`)",
    OK,
    "Matches elements that follow another sibling, not necessarily directly.",
    {
      aliases: ["~", "general sibling"],
      related: ["selector-next-sibling"],
    },
  ),
  ...(
    [
      [":hover", "Matches an element the pointer is over."],
      [":active", "Matches an element that is being activated, for example while it is pressed."],
      [":focus", "Matches the element that has focus."],
      [":focus-visible", "Matches the focused element when focus should be shown, such as after keyboard navigation."],
      [":focus-within", "Matches an element that has focus or contains the focused element."],
    ] as const
  ).map(([name, summary]) =>
    pc(name, OK, summary, {
      limitations: [STATE_LIMIT],
      related: [...STATES.filter((s) => s !== `pseudo-${name.slice(1)}`), "selector-ancestor-state"],
    }),
  ),
  sel(
    "selector-ancestor-state",
    "State on an ancestor compound",
    OK,
    "A user-action pseudo-class on an ancestor in a selector, such as `.menu:focus .item`.",
    {
      values: [
        v(":hover, :active on an ancestor", OK),
        v(":focus, :focus-visible, :focus-within on an ancestor", OK, undefined, "0.3.0"),
      ],
      limitations: ["Only one ancestor per state."],
      notes: ["Sibling selectors track interaction states on a preceding element, including negated states."],
      related: STATES,
    },
  ),
  ...(
    [
      [":disabled", "Matches form controls that are disabled."],
      [":enabled", "Matches form controls that are enabled."],
      [":checked", "Matches checkboxes, radio buttons and options that are checked or selected."],
      [":indeterminate", "Matches a checkbox in an indeterminate state, partly checked."],
      [":fullscreen", "Matches the element that is in fullscreen mode."],
      [":root", "Matches the root element of the document."],
      [":empty", "Matches elements that have no children."],
      [":first-child", "Matches an element that is the first of its siblings."],
      [":last-child", "Matches an element that is the last of its siblings."],
      [":only-child", "Matches an element that has no siblings."],
      [":nth-last-child()", "Matches elements by their position among their siblings, counting from the end."],
      [":nth-of-type()", "Matches elements by their position among siblings of the same type."],
      [
        ":nth-last-of-type()",
        "Matches elements by their position among siblings of the same type, counting from the end.",
      ],
      [":first-of-type", "Matches an element that is the first of its type among its siblings."],
      [":last-of-type", "Matches an element that is the last of its type among its siblings."],
      [":only-of-type", "Matches an element that has no siblings of the same type."],
    ] as const
  ).map(([name, summary]) => pc(name, OK, summary)),
  pc(":nth-child()", OK, "Matches elements by their position among their siblings.", {
    values: [v(":nth-child(… of S)", NO)],
    related: ["pseudo-nth-last-child", "pseudo-nth-of-type"],
  }),
  pc(":not()", OK, "Matches elements that do not match any of the selectors given.", {
    related: ["pseudo-is", "pseudo-where"],
  }),
  pc(":is()", OK, "Matches any supported argument and ignores invalid alternatives.", {
    related: ["pseudo-where", "pseudo-not"],
  }),
  pc(":where()", OK, "Matches any supported argument with zero specificity and ignores invalid alternatives.", {
    related: ["pseudo-is", "pseudo-not"],
  }),
  pc(":has()", PART, "Matches elements that have a descendant or sibling matching the selector given.", {
    notes: ["Descendant, `>`, `+` and `~` relations are supported."],
    limitations: [
      "`:has()` cannot be nested.",
      "A user-action state inside `:has()` is not supported.",
      "It does not work in `querySelector()`, `querySelectorAll()`, `matches()` or `closest()`: the query matches nothing and prints an advisory. Filter the results in script instead.",
    ],
    aliases: ["parent selector"],
  }),
  pc(":scope", OK, "Matches the element a selector is scoped to, such as the element `querySelector()` is called on.", {
    notes: ["Supported in `querySelector()`."],
  }),
  pc(":required", OK, "Matches required controls that support the required attribute."),
  pc(":optional", OK, "Matches controls that support the required attribute and omit it."),
  pc(":read-only", OK, "Matches elements the user cannot edit."),
  pc(":read-write", OK, "Matches editable inputs, textareas and editable content."),
  pc(":default", OK, "Matches the default submit button, initially checked controls and initially selected options."),
  pc(":open", PART, "Matches an open details element."),
  pc(":dir()", PART, "Matches ltr. The layout direction is left to right."),
  pc(":lang()", PART, "Selects elements by their own or inherited language.", {
    since: "Unreleased",
    notes: [
      "The nearest `lang` attribute wins, starting with the element itself. Changing or removing it updates styles and DOM queries.",
      "Language tags match case-insensitively by whole subtags. `:lang(hy)` matches `hy-AM` and `HY`, but excludes `hye`.",
    ],
    limitations: [
      "Skathi does not canonicalize deprecated language tags. Use the same language code in the selector and the markup.",
    ],
    related: ["pseudo-root", "selector-attribute"],
  }),
  ...[":visited", ":target", ":autofill", ":popover-open"].map((name) =>
    pc(name, PART, "Accepted in selectors and never matches."),
  ),
  ...(
    [
      [":placeholder-shown", "Matches an input or textarea that is showing its placeholder."],
      [":valid", "Matches a valid control or a form or fieldset with no invalid controls."],
      [":invalid", "Matches an invalid control or its form or fieldset."],
      [":in-range", "Matches a control whose value satisfies its range limits."],
      [":out-of-range", "Matches a control whose value falls outside its range limits."],
      [":user-valid", "Matches form fields that validate after the user has interacted with them."],
      [":user-invalid", "Matches form fields that do not validate after the user has interacted with them."],
    ] as const
  ).map(([name, summary]) => pc(name, OK, summary)),
  ...(
    [
      [":link", "Matches links that have not been visited."],
      [":any-link", "Matches every element that is the source anchor of a link."],
      [":modal", "Matches an element in a modal state, such as a dialog opened with `showModal()`."],
      [":defined", "Matches elements that are defined, including registered custom elements."],
    ] as const
  ).map(([name, summary]) => pc(name, NO, summary)),
  pe("::placeholder", OK, "Selects the placeholder text of an input or textarea.", {
    related: ["pseudo-placeholder-shown"],
  }),
  pe("::selection", OK, "Selects the part of the document the user has selected."),
  pe("::mark()", OK, "Skathi: styles the text under a named mark of an `<sk-editor>`.", {
    notes: [
      "Font family, weight, style and size, color, background, underline and line-through apply.",
      "`border-radius` rounds the background; a mark over several rows rounds only its outer ends.",
    ],
    since: "0.8.0",
    related: ["pseudo-line", "pseudo-decoration"],
  }),
  pe("::line()", OK, "Skathi: styles the lines of an `<sk-editor>` that have a named block.", {
    notes: ["The text properties of `::mark()` apply, plus padding, border and background of the line's box."],
    since: "0.8.0",
    related: ["pseudo-mark", "pseudo-decoration"],
  }),
  pe("::decoration()", OK, "Skathi: styles the text under a named decoration of an `<sk-editor>`.", {
    notes: [
      "Only properties that do not move glyphs apply: color, background, `border-radius`, underline and line-through.",
      "A rounded background over several rows rounds only its outer ends, as `box-decoration-break: slice` does.",
    ],
    limitations: ["`border-radius` takes lengths; a percentage is ignored."],
    since: "0.8.0",
    related: ["pseudo-mark", "pseudo-line", "pseudo-gutter"],
  }),
  pe(
    "::gutter",
    OK,
    "Skathi: styles the gutter column of an `<sk-editor>`; `::gutter(name)` styles the gutter of lines with that line decoration.",
    {
      notes: [
        "`::gutter` takes background, color, font, horizontal padding, `border-right`, `width` and `min-width` (the whole column, padding and border included); `display: none` hides the gutter.",
        "`::gutter(name)` takes background, color, font weight and style.",
        "The gutter shows when there is a `::gutter` or `::line-number` rule, or a line decoration has gutter text. It does not scroll sideways.",
      ],
      since: "0.8.0",
      related: ["pseudo-line-number", "pseudo-decoration"],
    },
  ),
  pe("::line-number", OK, "Skathi: shows and styles the line numbers in the gutter of an `<sk-editor>`.", {
    notes: ["Color, font and `text-align` apply; numbers are right-aligned by default. `display: none` hides them."],
    since: "0.8.0",
    related: ["pseudo-gutter"],
  }),
  pe("::file-selector-button", OK, 'Selects the button of an `<input type="file">`.'),
  ...(
    [
      ["::-webkit-slider-thumb", "Selects the thumb of a range input in WebKit and Blink browsers."],
      ["::-webkit-slider-runnable-track", "Selects the track of a range input in WebKit and Blink browsers."],
      ["::-moz-range-thumb", "Selects the thumb of a range input in Firefox."],
      ["::-moz-range-track", "Selects the track of a range input in Firefox."],
      ["::-webkit-color-swatch", "Selects the color swatch of a color input in WebKit and Blink browsers."],
    ] as const
  ).map(([name, summary]) =>
    pe(name, OK, summary, {
      notes: ["Styles range and color inputs."],
      ...(name.startsWith("::-moz-range") ? { aliases: ["::-moz-range-*"] } : {}),
    }),
  ),
  pe("::-moz-range-progress", NO, "Selects the filled part of a range input's track in Firefox.", {
    limitations: ["Matches nothing, without an advisory."],
    workaround: "Color the filled part with `accent-color`.",
    aliases: ["::-moz-range-*"],
    related: ["accent-color"],
  }),
  pe("::first-line", NO, "Selects the first line of a block of text."),
  pe("::first-letter", NO, "Selects the first letter of a block of text."),
  pe("::backdrop", NO, "Selects the box rendered behind a fullscreen element or a modal dialog."),
  pe("::highlight()", NO, "Selects text ranges registered with the CSS Custom Highlight API."),
  pc(":host", NO, "Matches the shadow host from inside its shadow DOM.", { limitations: [SHADOW_DOM_LIMIT] }),
  pe("::part()", NO, "Selects an element inside a shadow tree that has a matching `part` attribute.", {
    limitations: [SHADOW_DOM_LIMIT],
  }),
  pe("::slotted()", NO, "Selects elements placed into a slot of a shadow DOM.", {
    limitations: [SHADOW_DOM_LIMIT],
    notes: ["Vue's `:slotted()` in `<style scoped>` is a different feature and works."],
    related: ["feature-scoped-styles"],
  }),
  sel("selector-namespace", "Namespaced selectors", PART, "Match elements in a given XML namespace, such as `svg|a`.", {
    values: [
      v("*|div", OK, "Matches elements named div."),
      v("|div", PART, "Matches by tag without checking the namespace."),
      v("named prefixes and namespaced attributes", NO),
    ],
    aliases: ["svg|a", "|"],
    related: ["at-namespace"],
  }),
]);

const atRules = section("At-rules", [
  at("@media", OK, "Applies styles only when a media query matches, such as a minimum window width.", {
    notes: [
      "Media lengths use 16px for both `em` and `rem`, and the initial font’s normal line height for `lh` and `rlh`. Unknown features stay unknown under `not`. A true branch of `or` can still match.",
    ],
    related: ["media-width", "media-prefers-color-scheme", "media-types"],
  }),
  at("@supports", OK, "Applies styles only when the engine supports the declarations or selectors tested.", {
    notes: [
      "Uses the same declaration and selector checks as `CSS.supports()`. Some accepted values leave the native layout unchanged.",
    ],
    aliases: ["CSS.supports()", "feature queries"],
  }),
  at("@container", OK, "Applies styles based on the size of an ancestor query container.", {
    since: "0.4.0",
    notes: [
      "Size queries accept `width`, `height`, `inline-size`, `block-size`, `aspect-ratio` and `orientation`. Combine conditions with `and`, `or` and `not`. Lengths and ratios also support range comparisons. Lengths can use CSS pixels, physical units, `rem` or the container's `em`. The `lh` unit uses the query container’s computed line height and `rlh` uses the root’s. Use `container-type: size` to query an ancestor's ratio or orientation.",
      "An optional name picks the nearest ancestor with that `container-name`; otherwise the nearest container that can answer every feature in the query.",
      "Style queries on custom properties: `style(--theme: dark)` and `style(--dense)`.",
      "Nests inside `@media`, `@supports` and another `@container`, and holds `@media` blocks.",
      "The query sees the container's content box as the frame lays it out, including while a transition or animation resizes it; `getBoundingClientRect()` and `ResizeObserver` see the restyled layout.",
    ],
    limitations: [
      "A query that uses an unsupported feature (scroll-state queries, style queries on standard properties, `%` or viewport units) drops its whole block, with an advisory.",
      "A query container in a pop-out window settles a frame late after that window's own layout moves it.",
    ],
    aliases: ["container queries", "@container aspect-ratio", "@container orientation"],
    related: ["container-type", "container-name", "container", "unit-container", "aspect-ratio", "media-aspect-ratio"],
  }),
  at("@layer", OK, "Declares cascade layers that control the order of precedence of groups of rules.", {
    notes: [
      "First appearance sets the order, including nested and anonymous layers. Unlayered styles win normal conflicts. Important declarations reverse layer order.",
    ],
    aliases: ["cascade layers"],
    related: ["feature-tailwind-4"],
  }),
  at("@haptic-pattern", OK, "Defines a sequence of timed tactile pulses.", {
    ...hapticCss,
    notes: [
      "Name the sequence with a dashed identifier. Each time in ms or s specifies one pulse with optional intensity and sharpness. The binding's intensity multiplies each pulse.",
      "A trigger captures the device for the whole sequence. Retriggering the binding replaces its pending pulses. When the platform cannot prepare a generic pulse, the fallback descriptor requests one semantic effect.",
    ],
    related: ["haptic", "haptic-intensity", "haptic-sharpness"],
  }),
  at("@position-try", OK, "Describes another position for an anchored element, for `position-try-fallbacks`.", {
    since: "0.15.0",
    notes: [
      "Sets insets, margins, sizes, `align-self`, `justify-self`, `position-anchor` and `position-area`. Other properties and `!important` are dropped, with an advisory.",
      "`var()` reads the variables of the element that uses the rule.",
      "When several rules have the name, the last one in the strongest layer applies, as with `@keyframes`.",
    ],
    related: ["position-try-fallbacks", "position-try-order", "position-area"],
    aliases: ["anchor positioning"],
  }),
  at("@keyframes", OK, "Defines the intermediate steps of a CSS animation.", {
    aliases: ["-webkit-keyframes"],
    related: ["animation", "feature-web-animations"],
  }),
  at("@font-face", OK, "Defines a custom font from a font file that `font-family` can then use.", {
    notes: ["TTF, OTF, WOFF and WOFF2 fonts are supported.", "`FontFace` from script works too."],
    aliases: ["FontFace", "web fonts"],
    related: ["font-family"],
  }),
  at("@import", PART, "Imports the rules of another stylesheet.", {
    notes: ["`sk dev` and `sk build` inline local files."],
    limitations: ["Remote URLs are not imported."],
  }),
  at("@property", PART, "Registers a custom property with a syntax, inheritance and initial value.", {
    notes: [
      "Typed properties store computed values. For example, an inherited `2em` length keeps the pixel size it had on the parent. The universal syntax `*` keeps token text.",
      "A missing value uses the registered initial value unless the property inherits a value from its parent. With `*` and no initial value, `var()` can supply a fallback.",
      "Transitions and `@keyframes` interpolate numbers, integers, lengths, percentages, colors, angles, times, transforms and compatible lists. Declarations that read the property through `var()` follow each frame.",
    ],
    limitations: ["`element.animate()` does not interpolate registered custom properties."],
    related: ["custom-properties", "feature-tailwind-4"],
  }),
  at("@function", OK, "Defines a custom function that returns a value computed from its arguments.", {
    since: "0.4.0",
    notes: [
      "Parameters take an optional type (`<length>`, `<color>`, `type(<number> | auto)`, `*`) and an optional default, which may read an earlier parameter. `returns` sets the result's type.",
      "The body holds `result` and local custom properties, which can read the parameters and the calling element's custom properties, and `@media`, `@supports` and `@container` blocks around them. Containers are the calling element's.",
      "An argument or result that does not match its type, an unknown function, a missing argument and a function that calls itself make the declaration invalid at computed-value time, as with `var()`.",
      "The last active definition in the strongest layer wins.",
    ],
    limitations: [
      "Arguments and results are substituted as written once their type is checked, not as computed values: an `em` in an argument resolves where the result is used.",
      "A definition inside a top-level `@container` block applies regardless of the container.",
    ],
    related: ["dashed-function", "function-var", "custom-properties", "at-property"],
  }),
  at("@scope", NO, "Scopes styles to a subtree of the document, with an optional lower boundary.", {
    workaround: "Use `<style scoped>`.",
    related: ["feature-scoped-styles"],
  }),
  at("@starting-style", PART, "Defines the starting values a transition runs from when an element is first rendered.", {
    since: "0.7.0",
    notes: [
      "Use a top-level block of style rules or nest a block of declarations directly in a style rule.",
      "Starting declarations enter the ordinary cascade and inherit from the parent’s after-change style. They apply when a box is inserted or revealed from `display: none`.",
    ],
    limitations: ["Nested relative selectors have limited support."],
    related: ["transition", "transition-behavior", "display", "translate"],
  }),
  at("@page", NO, "Sets the margins and size of pages when printing."),
  at("@namespace", NO, "Declares an XML namespace for the selectors of a stylesheet.", {
    related: ["selector-namespace"],
  }),
  at("@counter-style", NO, "Defines a custom counter style for list markers and counters.", {
    workaround: 'Use `::before { content: "…" }`.',
    related: ["list-style-type"],
  }),
  at("@font-feature-values", NO, "Names a font's alternate glyph sets for use with `font-variant-alternates`."),
]);

const mediaFeatures = section("Media features", [
  feat("media-types", "Media types", OK, "The kind of device a media query targets: `screen`, `print` or `all`.", {
    values: [v("screen", OK), v("all", OK), v("print", OK, "Never matches.")],
    aliases: ["screen", "print", "all"],
    related: ["at-media"],
  }),
  mf("width", PART, "Tests the width of the viewport.", {
    limitations: [MEDIA_SIZE_LIMIT],
    aliases: ["min-width", "max-width"],
    related: ["media-height", "media-range-syntax", "at-media"],
  }),
  mf("height", PART, "Tests the height of the viewport.", {
    limitations: [MEDIA_SIZE_LIMIT],
    aliases: ["min-height", "max-height"],
    related: ["media-width", "media-range-syntax", "at-media"],
  }),
  feat(
    "media-range-syntax",
    "Range syntax",
    PART,
    "Writes a media query as a comparison, such as `(400px <= width < 800px)`.",
    {
      limitations: [MEDIA_SIZE_LIMIT],
      aliases: ["<=", ">=", "media query range"],
      related: ["media-width", "media-height"],
    },
  ),
  mf("currently-power-scheme", OK, "Tests the active system power profile.", {
    skathiOnly: true,
    since: "0.7.0",
    values: [v("balanced", OK), v("saving", OK), v("performance", OK)],
    notes: [
      "The bare feature always matches. Systems without an explicit profile report `balanced`. A power source change alone does not select a profile.",
      "An awake hold leaves the selected profile alone. Use [`power.keepAwake()`](/std/power/) to prevent idle sleep while a task runs.",
    ],
    related: ["media-currently-compute-pressure", "effect-quality"],
  }),
  mf("currently-compute-pressure", OK, "Tests the current CPU pressure state.", {
    skathiOnly: true,
    since: "0.7.0",
    values: [v("nominal", OK), v("fair", OK), v("serious", OK), v("critical", OK)],
    notes: ["The bare feature always matches. Use discrete keyword queries and `matchMedia` change events."],
    related: ["media-currently-power-scheme", "effect-quality"],
  }),
  mf("prefers-color-scheme", OK, "Tests whether the user prefers a light or dark color scheme.", {
    notes: [
      "Follows `appWindow.theme` when it is `light` or `dark`, and the system setting under `system`, the default.",
    ],
    aliases: ["dark mode"],
    related: ["function-light-dark", "color-scheme"],
  }),
  mf("prefers-reduced-motion", OK, "Tests whether the user asked for less motion.", {
    notes: ["Follows the system settings."],
  }),
  mf("resolution", OK, "Tests the pixel density of the output device.", {
    notes: ["`dppx`, `dpi` and `dpcm` are supported."],
    aliases: ["min-resolution", "max-resolution", "dppx"],
    related: ["media-webkit-device-pixel-ratio"],
  }),
  mf("display-mode", OK, "Tests how the app is displayed: in a browser tab, standalone, fullscreen, and so on.", {
    values: [
      v("standalone", OK),
      v("window-controls-overlay", OK),
      v("fullscreen", OK),
      v("browser", OK, "Never matches."),
    ],
  }),
  mf("pointer", OK, "Tests the accuracy of the primary pointing device.", {
    related: ["media-any-pointer", "media-hover"],
  }),
  mf("hover", OK, "Tests whether the primary pointing device can hover over elements.", {
    related: ["media-any-hover", "media-pointer"],
  }),
  mf("any-pointer", PART, "Tests the accuracy of any available pointing device.", {
    platforms: { windows: OK, macos: PART, linux: OK },
    values: [
      v("fine", OK, "Matches while a mouse is present, on Windows unless the device is used as a tablet."),
      v("coarse", PART, "Matches while a touch screen is present (Windows; Linux on Wayland)."),
      v("none", OK, "Matches only with neither a mouse nor a touch screen."),
    ],
    limitations: ["`coarse` never matches on macOS, whose touch input the host does not deliver."],
    related: ["media-pointer"],
  }),
  mf("any-hover", OK, "Tests whether any available pointing device can hover over elements.", {
    related: ["media-hover"],
  }),
  feat(
    "media-logical-operators",
    "Logical operators in media queries",
    OK,
    "Combine, negate or list media queries with `and`, `or`, `not`, `only` and commas.",
    {
      aliases: ["and", "or", "not", "only", "comma"],
      related: ["at-media"],
    },
  ),
  mf("orientation", OK, "Tests whether the viewport is in portrait or landscape orientation.", {
    notes: ["A square viewport counts as portrait."],
    related: ["media-width", "media-height", "at-container"],
  }),
  mf("aspect-ratio", NO, "Tests the width-to-height ratio of the viewport.", {
    notes: [
      "The viewport query evaluates to unknown. The `aspect-ratio` property sizes an element, and `@container (aspect-ratio > 1/1)` tests an ancestor with `container-type: size`.",
    ],
    workaround: "For an exact window ratio, compare `innerWidth` and `innerHeight` on resize.",
    aliases: ["min-aspect-ratio", "max-aspect-ratio"],
    related: ["aspect-ratio", "at-container", "media-width", "media-height"],
  }),
  mf("prefers-contrast", OK, "Tests whether the user asked for more or less contrast."),
  mf("prefers-reduced-transparency", PART, "Tests whether the user asked for less transparency.", {
    since: "0.4.0",
    platforms: { windows: OK, macos: PART, linux: PART },
    notes: [
      "On Windows, `reduce` matches while Settings > Personalization > Colors > Transparency effects is off, and updates as soon as it changes.",
    ],
    limitations: ["macOS and Linux always answer `no-preference`."],
    related: ["media-prefers-reduced-motion", "media-prefers-color-scheme"],
  }),
  mf("forced-colors", OK, "Tests whether the system enforces a limited color palette, such as a high-contrast mode."),
  mf("inverted-colors", PART, "Tests whether the system inverts colors.", {
    platforms: { windows: PART, macos: OK, linux: PART },
    limitations: [
      "Only macOS follows the system setting. Windows and Linux report `none` unless overridden in devtools.",
    ],
  }),
  mf("color", NO, "Tests the number of bits per color component of the output device."),
  mf("color-gamut", NO, "Tests the range of colors the output device can show."),
  mf("dynamic-range", PART, "Tests whether the output device supports high dynamic range.", {
    since: "0.4.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: [
      "`high` matches while the window's display is in HDR (Windows' HDR mode, a Mac screen with EDR headroom); `standard` always matches. It follows the window to another display.",
    ],
    limitations: ["Linux always answers `standard`."],
    related: ["media-video-dynamic-range", "dynamic-range-limit"],
  }),
  mf("video-dynamic-range", PART, "Tests whether the output device supports high dynamic range for video.", {
    since: "0.4.0",
    platforms: { windows: OK, macos: OK, linux: PART },
    notes: ["Answers as `dynamic-range` does: a window draws video and the page alike."],
    limitations: ["Linux always answers `standard`."],
    related: ["media-dynamic-range"],
  }),
  mf("scripting", OK, "Tests whether scripting is available."),
  mf("update", NO, "Tests how quickly the output device can change what it shows."),
  mf("-webkit-device-pixel-ratio", NO, "Tests the device pixel ratio; the non-standard predecessor of `resolution`.", {
    workaround: "Use `resolution` and `width`.",
    aliases: ["-webkit-min-device-pixel-ratio", "-webkit-max-device-pixel-ratio"],
    related: ["media-resolution"],
  }),
  mf("device-width", OK, "Tests the width of the output device's screen.", {
    since: "0.4.0",
    notes: [
      "The width of the monitor the window is on, in CSS pixels: `screen.width`. It updates when the window moves to another monitor.",
    ],
    limitations: [MEDIA_SIZE_LIMIT],
    aliases: ["min-device-width", "max-device-width"],
    related: ["media-width", "media-device-height"],
  }),
  mf("device-height", OK, "Tests the height of the output device's screen.", {
    since: "0.4.0",
    notes: ["The height of the monitor the window is on, in CSS pixels: `screen.height`."],
    limitations: [MEDIA_SIZE_LIMIT],
    aliases: ["min-device-height", "max-device-height"],
    related: ["media-height", "media-device-width"],
  }),
  feat(
    "media-custom-media",
    "Custom media queries",
    NO,
    "Name a media query with `@custom-media --name` and reuse it as `(--name)`.",
    { aliases: ["@custom-media", "--name"] },
  ),
]);

const valuesAndUnits = section("Values and units", [
  unit("px", OK, "An absolute length unit: one CSS pixel.", { related: ["unit-em", "unit-rem"] }),
  unit("%", OK, "A percentage of a reference value, usually a size of the containing block.", {
    slug: "unit-percent",
    aliases: ["percentage"],
  }),
  unit("em", OK, "A length relative to the element's font size.", { related: ["unit-rem"] }),
  unit("rem", OK, "A length relative to the root element's font size.", { related: ["unit-em"] }),
  unit("ch", OK, "A length equal to the advance width of the `0` glyph in the element's font.", {
    related: ["unit-rch"],
  }),
  unit("ex", OK, "A length equal to the x-height of the element's font.", { related: ["unit-rex"] }),
  unit("rch", PART, "A length equal to the advance width of the `0` glyph in the root element's font.", {
    limitations: [ROOT_HALF_EM("rch")],
    related: ["unit-ch"],
  }),
  unit("rex", PART, "A length equal to the x-height of the root element's font.", {
    limitations: [ROOT_HALF_EM("rex")],
    related: ["unit-ex"],
  }),
  ...(
    [
      ["vw", "1% of the viewport's width.", ["svw", "lvw", "dvw"]],
      ["vh", "1% of the viewport's height.", ["svh", "lvh", "dvh"]],
      ["vmin", "1% of the viewport's smaller dimension.", ["svmin", "lvmin", "dvmin"]],
      ["vmax", "1% of the viewport's larger dimension.", ["svmax", "lvmax", "dvmax"]],
      ["vi", "1% of the viewport's size along the inline axis.", ["svi", "lvi", "dvi"]],
      ["vb", "1% of the viewport's size along the block axis.", ["svb", "lvb", "dvb"]],
    ] as const
  ).map(([name, summary, variants]) =>
    unit(name, OK, `A viewport length unit: ${summary}`, { notes: [VIEWPORT_NOTE], aliases: [...variants] }),
  ),
  ...(
    [
      ["in", "An absolute length unit: one inch, 96px."],
      ["cm", "An absolute length unit: one centimeter."],
      ["mm", "An absolute length unit: one millimeter."],
      ["pt", "An absolute length unit: one point, 1/72 of an inch."],
      ["pc", "An absolute length unit: one pica, 12 points."],
      ["Q", "An absolute length unit: a quarter of a millimeter."],
    ] as const
  ).map(([name, summary]) => unit(name, PART, summary, ABSOLUTE_UNIT)),
  unit("lh", OK, "A length equal to the element's computed line height.", {
    notes: [
      "On `font-size` and `line-height`, `lh` uses the parent’s line height. With `line-height: normal`, it uses the font metrics used for text layout.",
      "For example, `height: calc(2lh + 4px)` reserves two lines and four extra pixels.",
    ],
    related: ["unit-rlh"],
  }),
  unit("rlh", OK, "A length equal to the root element's computed line height.", {
    notes: ["On the root’s own `font-size` and `line-height`, `rlh` uses the initial line height."],
    related: ["unit-lh"],
  }),
  unit("Container query units", OK, "Lengths relative to the size of a query container, such as `cqw` and `cqh`.", {
    slug: "unit-container",
    since: "0.4.0",
    notes: [
      "`cqw` and `cqi` are a percent of the nearest `inline-size` or `size` container's content width, `cqh` and `cqb` of the nearest `size` container's content height; `cqmin` and `cqmax` take the smaller or larger. With no such container they use the window.",
      "Work in stylesheets, inline styles, `calc()` and `var()`.",
    ],
    limitations: ["Inside `@keyframes` they resolve against the window."],
    aliases: ["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"],
    related: ["at-container"],
  }),
  fn("calc()", PART, "Computes a value from an arithmetic expression, which can mix units.", {
    limitations: [
      "Mixing `%` and a length works in sizes, `flex-basis`, insets, margins, padding, gaps and `border-radius`.",
      "In `translate()`, `translateX()` and `translateY()`, a `calc()` that mixes `%` or font-relative units with `px`, such as `calc(-100% - 8px)`, is skipped with an advisory while the other transform functions apply. Chain functions instead: `translateX(-100%) translateX(-8px)`.",
    ],
    related: ["function-min", "function-max", "function-clamp"],
  }),
  fn("min()", PART, "Returns the smallest of several values.", {
    notes: ["Width, height and their min/max bounds accept mixed percentages and lengths."],
    related: ["function-max", "function-clamp", "function-calc"],
  }),
  fn("max()", PART, "Returns the largest of several values.", {
    notes: ["Width, height and their min/max bounds accept mixed percentages and lengths."],
    related: ["function-min", "function-clamp", "function-calc"],
  }),
  fn("clamp()", PART, "Clamps a value between a minimum and a maximum.", {
    notes: ["Width, height and their min/max bounds accept mixed percentages and lengths."],
    related: ["function-min", "function-max", "function-calc"],
  }),
  ...(
    [
      ["round()", "Rounds a value to a multiple of an interval, using a rounding strategy."],
      ["mod()", "Returns the modulus of two values, with the sign of the divisor."],
      ["abs()", "Returns the absolute value of its argument."],
      ["sign()", "Returns -1, 0 or 1 depending on the sign of its argument."],
      ["pow()", "Raises a number to a power."],
      ["sqrt()", "Returns the square root of a number."],
      ["hypot()", "Returns the square root of the sum of the squares of its arguments."],
      ["exp()", "Returns e raised to the power of a number."],
      ["log()", "Returns the logarithm of a number, in base e or a given base."],
      ["sin()", "Returns the sine of an angle."],
      ["cos()", "Returns the cosine of an angle."],
      ["tan()", "Returns the tangent of an angle."],
      ["asin()", "Returns the arcsine of a number, as an angle."],
      ["acos()", "Returns the arccosine of a number, as an angle."],
      ["atan()", "Returns the arctangent of a number, as an angle."],
      ["atan2()", "Returns the angle of a point from its y and x coordinates."],
    ] as const
  ).map(([name, summary]) =>
    fn(name, OK, summary, {
      notes: [CONST_MATH],
      ...(/^(a?(sin|cos|tan)|atan2)\(/.test(name) ? { aliases: ["trigonometry"] } : {}),
    }),
  ),
  fn("sibling-index()", PART, "Returns the element’s one-based index among its element siblings.", {
    since: "0.7.0",
    notes: [
      "Use directly in numeric values or in `calc()`, including lengths, times, and angles. Generated pseudo-elements use the position of their originating element.",
    ],
    limitations: ["Numeric values use the mapper’s supported CSS math and property grammars."],
    related: ["function-sibling-count", "function-calc", "transition-delay", "animation-delay", "rotate"],
  }),
  fn("sibling-count()", PART, "Returns the number of element children of the element’s parent.", {
    since: "0.7.0",
    notes: [
      "The count includes the element itself. Generated pseudo-elements use the count of their originating element.",
    ],
    limitations: ["Numeric values use the mapper’s supported CSS math and property grammars."],
    related: ["function-sibling-index", "function-calc", "rotate"],
  }),
  fn("var()", OK, "Inserts the value of a custom property.", {
    notes: ["Fallbacks are supported."],
    related: ["custom-properties"],
  }),
  prop("Custom properties (`--*`)", OK, "Properties whose names start with `--`, holding values that `var()` reads.", {
    slug: "custom-properties",
    notes: [
      "Unregistered custom properties inherit. `var(--name, fallback)` uses its fallback when the property is missing or invalid.",
      'A matching state rule can change a custom property for the element and its descendants. `getComputedStyle(element).getPropertyValue("--name")` returns the value for the current state.',
    ],
    aliases: ["--*", "css variables"],
    related: ["function-var", "pseudo-hover", "at-property"],
  }),
  kw(
    "dashed-function",
    "<dashed-function>",
    OK,
    "A call of a custom function defined with `@function`, such as `--pad(8px)`.",
    {
      since: "0.4.0",
      notes: [
        "Works anywhere a value goes, including inside `var()` fallbacks, `calc()`, other functions, custom properties, `@keyframes` and `element.animate()`.",
        "Arguments may hold `var()` and other calls. An argument with a comma in it is wrapped in braces: `--first({a, b})`.",
      ],
      aliases: ["custom functions", "css functions"],
      related: ["at-function", "function-var"],
    },
  ),
  fn("env()", OK, "Inserts a value defined by the user agent, such as safe-area insets.", {
    values: [v("safe-area-inset-*", OK), v("titlebar-area-*", OK, "Window Controls Overlay.")],
    aliases: ["safe-area-inset", "titlebar-area", "window controls overlay"],
  }),
  fn("attr()", NO, "Uses the value of an attribute of the element in a property value.", { related: ["content"] }),
  kw("keyword-inherit", "inherit", PART, "Makes a property take its value from the parent element.", {
    notes: [
      "Works on `background-color`, `outline-color`, `border-color` and its sides, `border-radius` and its corners, on custom properties, and on properties that inherit anyway, such as `color` and `font-size`.",
    ],
    limitations: ["For other non-inherited properties, write the parent's value directly."],
    related: ["keyword-initial", "keyword-unset", "keyword-revert"],
  }),
  kw("keyword-initial", "initial", PART, "Sets a property to its initial value.", {
    notes: [
      "Works on the insets (`top`, `inset` and the others, where it is `auto`), on `text-shadow` and on custom properties.",
    ],
    limitations: ["On other properties it is not applied, with an advisory."],
    workaround: "Write the initial value itself, such as `none` or `auto`.",
    related: ["keyword-inherit", "keyword-unset", "keyword-revert"],
  }),
  kw("keyword-unset", "unset", PART, "Resets a property to `inherit` if it inherits, or to `initial` if it does not.", {
    notes: ["Works on the insets (`top`, `inset` and the others, where it is `auto`) and on custom properties."],
    limitations: ["On other properties it is not applied, with an advisory."],
    workaround: "Write the initial value itself, such as `none` or `auto`.",
    related: ["keyword-inherit", "keyword-initial", "keyword-revert"],
  }),
  kw(
    "keyword-revert",
    "revert",
    PART,
    "Rolls a property back to the value of the previous cascade origin, such as the user-agent stylesheet.",
    {
      notes: ["Works on custom properties."],
      limitations: ["On other properties it is not applied, with an advisory."],
      related: ["keyword-inherit", "keyword-initial", "keyword-unset"],
    },
  ),
  sh("all", NO, "Resets every property of an element, except `direction` and `unicode-bidi`, at once.", {
    related: ["keyword-initial", "keyword-unset", "keyword-revert"],
  }),
  fn("calc-size()", OK, "Performs calculations on intrinsic sizes such as `auto` or `fit-content`.", {
    since: "0.4.0",
    notes: [
      "Works in `width`, `height`, their `min-*` and `max-*`, the logical sizes and `flex-basis`: `calc-size(auto, size + 20px)`, `calc-size(fit-content, size * .5)`.",
      "The basis is `auto`, `min-content`, `max-content`, `fit-content`, `content` (in `flex-basis`), `any`, a length or percentage, or another `calc-size()`. Layout measures the box at its basis and `size` is that measured size.",
      "Interpolates with lengths and with another `calc-size()` of the same basis, so `height: 0` to `calc-size(auto, size)` transitions; `interpolate-size: allow-keywords` does the same for `auto`.",
    ],
    limitations: [
      "The calculation is linear in `size`: `min()`, `max()`, `clamp()` and the stepped functions around `size`, and a percentage multiplied by `size`, make the declaration invalid.",
      "A box is measured with every other `calc-size()` box in the same layout at its basis, so a `calc-size()` box inside another sees its parent's basis size.",
      "`stretch` is not a basis.",
    ],
    related: ["function-calc", "interpolate-size", "width", "height", "flex-basis"],
  }),
  fn("anchor-size()", OK, "Returns a size of an anchor element, for sizing a positioned element.", {
    since: "0.15.0",
    notes: [
      "Works in `width`, `height`, their `min-*` and `max-*`, the insets and the margins of an `absolute` or `fixed` box.",
      "`anchor-size(--name width)` names the anchor and the size. Without a name it reads the one in `position-anchor`; without a size, the one of the property's own axis.",
      "The second argument is used when there is no such anchor. Without it the property is `auto`, and a margin is 0.",
    ],
    limitations: ["Not applied in `@keyframes` and `element.animate()`."],
    related: ["function-anchor", "anchor-name", "position-anchor"],
    aliases: ["anchor positioning"],
  }),
]);

const vendorPrefixes = section("Vendor prefixes", [
  feat(
    "feature-vendor-prefixes",
    "Vendor-prefixed properties",
    PART,
    "Browser-specific spellings of properties, such as `-webkit-transform`, kept for older engines.",
    {
      notes: [
        `Skathi recognizes the following vendor-prefixed declarations. Each has the support of the underlying property: ${webkitNames.map((name) => "\`-webkit-" + name + "\`").join(", ")}.`,
      ],
      limitations: [
        "Every other vendor-prefixed property (`-moz-`, `-ms-`, `-o-`, and the remaining `-webkit-` ones such as `-webkit-touch-callout` or `-webkit-tap-highlight-color`) is dropped without an advisory, as Chromium drops what it does not know.",
        "`-webkit-mask-*` applies when the same block has no unprefixed twin at the same importance.",
        "The legacy flexbox does not lay out: `display: -webkit-box` lays out as `block`, `-webkit-box-orient`, `-webkit-box-align` and `-webkit-box-pack` are accepted and change nothing, and the other `-webkit-box-*` properties are not applied. Use `display: flex`.",
      ],
      workaround: "Write unprefixed properties.",
      aliases: [
        "-webkit-",
        "-moz-",
        "-ms-",
        "-o-",
        "prefixes",
        "-webkit-box-*",
        "-webkit-text-size-adjust",
        "-webkit-tap-highlight-color",
      ],
      related: ["webkit-mask", "font-smoothing", "webkit-text-fill-color", "webkit-text-stroke", "webkit-box-reflect"],
    },
  ),
]);

const described: readonly CssEntry[] = [
  ...stylesheets,
  ...boxModel,
  ...layout,
  ...spacing,
  ...typography,
  ...color,
  ...backgrounds,
  ...effects,
  ...transforms,
  ...transitions,
  ...scrolling,
  ...interaction,
  ...svgSection,
  ...containment,
  ...generated,
  ...selectors,
  ...atRules,
  ...mediaFeatures,
  ...valuesAndUnits,
  ...vendorPrefixes,
];

const describedNames = new Set(
  described.filter((e) => e.kind === "property" || e.kind === "shorthand").map((e) => e.name),
);
export const additionalProperties = new Set([...nativeProperties.keys()].filter((name) => !describedNames.has(name)));
const summaries: Record<NativeProperty["status"], string> = {
  supported: "The app stylesheet applies this property.",
  partial: "The app stylesheet applies this property with limitations.",
  ignored: "The app stylesheet accepts this property without a visible effect.",
  unsupported: "The app stylesheet does not apply this property.",
  dropped: "The app stylesheet silently drops this vendor-prefixed spelling.",
};
export const entries: readonly CssEntry[] = [
  ...described,
  ...section(
    "Additional properties",
    [...additionalProperties].map((name) => {
      const property = nativeProperties.get(name)!;
      return nativeProp(name, summaries[property.status]);
    }),
    true,
  ),
];

export const entriesBySlug: ReadonlyMap<string, CssEntry> = new Map(entries.map((e) => [e.slug, e]));
