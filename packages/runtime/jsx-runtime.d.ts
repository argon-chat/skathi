import type { FunctionalComponent } from "@vue/runtime-core";

// The element types Vue templates are checked against: vue-tsc reads `JSX.IntrinsicElements` from
// `<vueCompilerOptions.lib>/jsx-runtime`. Attributes not listed are accepted unchecked.

type Booleanish = boolean | "true" | "false" | "";
type Numberish = number | `${number}`;

type Handlers<M> = { [K in keyof M as `on${Capitalize<K & string>}`]?: ((event: M[K]) => void) | undefined };

type ElementAttributes<M = {}> = Handlers<Omit<GlobalEventHandlersEventMap, keyof M> & M> & {
  [attribute: string]: unknown;
};

type SizeHints = { width?: Numberish | undefined; height?: Numberish | undefined };

interface SkMediaEventMap {
  loadstart: SkMediaEvent;
  loadedmetadata: SkMediaEvent;
  loadeddata: SkMediaEvent;
  canplay: SkMediaEvent;
  canplaythrough: SkMediaEvent;
  play: SkMediaEvent;
  playing: SkMediaEvent;
  pause: SkMediaEvent;
  seeking: SkMediaEvent;
  seeked: SkMediaEvent;
  timeupdate: SkMediaEvent;
  durationchange: SkMediaEvent;
  ratechange: SkMediaEvent;
  volumechange: SkMediaEvent;
  waiting: SkMediaEvent;
  ended: SkMediaEvent;
  error: SkMediaEvent;
  emptied: SkMediaEvent;
}

type MediaAttributes = ElementAttributes<SkMediaEventMap> &
  SizeHints & {
    src?: string | undefined;
    autoplay?: Booleanish | undefined;
    loop?: Booleanish | undefined;
    muted?: Booleanish | undefined;
    volume?: Numberish | undefined;
    playbackrate?: Numberish | undefined;
    currenttime?: Numberish | undefined;
  };

interface SkElements {
  input: ElementAttributes & {
    /** `type="color"`: the value carries alpha, and the picker shows an alpha slider. */
    alpha?: Booleanish | undefined;
    /** `type="color"`: the value's color space. */
    colorspace?: "limited-srgb" | "display-p3" | undefined;
    /** Skathi, `type="color"`: an HDR value in linear light, with an intensity in stops in the picker. */
    hdr?: Booleanish | undefined;
  };
  audio: MediaAttributes;
  video: MediaAttributes & { poster?: string | undefined; playsinline?: Booleanish | undefined };
  /** Shows the frames native code presents to the surface `name` (Rust: `skathi::surface(name)`). */
  "sk-surface": ElementAttributes &
    SizeHints & {
      name?: string | undefined;
      /** Present: a press does not focus the surface. */
      nofocus?: Booleanish | undefined;
    };
  /** Plays a Lottie animation (`.json` or `.lottie`). */
  lottie: ElementAttributes<{
    enterFrame: SkLottieFrameEvent;
    loopComplete: SkLottieLoopEvent;
    complete: SkLottieCompleteEvent;
    error: CustomEvent<{ message: string }> & { readonly message: string };
  }> &
    SizeHints & {
      src?: string | undefined;
      autoplay?: Booleanish | undefined;
      /** Present: loop forever. A number `n`: play `n` more times. */
      loop?: Booleanish | Numberish | undefined;
      speed?: Numberish | undefined;
      direction?: 1 | -1 | "1" | "-1" | "forward" | "reverse" | undefined;
      mode?: "normal" | "bounce" | undefined;
      /** Two source frame numbers: `"30,59"`. */
      segment?: string | undefined;
      objectfit?: "fill" | "contain" | "cover" | "scale-down" | "none" | undefined;
    };
  /** Rich text: marks, atoms (children with `atom="<id>"`) and line blocks; `v-model` binds its `SkEditorValue`. */
  "sk-editor": ElementAttributes<{
    beforeinput: InputEvent;
    input: InputEvent;
    change: SkEditorChangeEvent;
    selectionchange: Event;
    viewportchange: Event;
  }> & {
    value?: SkEditorValue | undefined;
    modelValue?: SkEditorValue | undefined;
    placeholder?: string | undefined;
    readonly?: Booleanish | undefined;
    readOnly?: Booleanish | undefined;
    maxlength?: Numberish | undefined;
    maxLength?: Numberish | undefined;
  };
  /** An animated sticker from Lottie (`.json`, `.tgs`) or WebM with alpha; copies of one source share a decode. */
  "sk-sticker": ElementAttributes<{ error: Event; ended: Event }> &
    SizeHints & {
      src?: string | undefined;
      play?: "auto" | "on" | "off" | undefined;
      once?: Booleanish | undefined;
      tint?: Booleanish | undefined;
      "max-fps"?: Numberish | undefined;
      maxFps?: Numberish | undefined;
      kind?: "auto" | "lottie" | "video" | "image" | undefined;
    };
}

type Camel<S extends string> = S extends `${infer Head}-${infer Tail}` ? `${Head}${Capitalize<Camel<Tail>>}` : S;

/** The elements the embedding program registers, declared by the `native-modules.d.ts` that `sk types` writes. */
type ProgramElements = {
  [Name in keyof SkathiElements.$Events]: ElementAttributes<{
    [E in keyof SkathiElements.$Events[Name] & string as Camel<E>]: CustomEvent<SkathiElements.$Events[Name][E]>;
  }>;
};
type ProgramComponents = { [Name in keyof ProgramElements]: FunctionalComponent<ProgramElements[Name]> };

declare global {
  namespace SkathiElements {
    /** The events of each element by name, with the type of their `detail`. */
    interface $Events {}
  }
}

type Tag = keyof HTMLElementTagNameMap | keyof SVGElementTagNameMap;

export declare namespace JSX {
  type IntrinsicElements = { [K in Exclude<Tag, keyof SkElements>]: ElementAttributes } & SkElements & {
      [tag: string]: ElementAttributes;
    };
}

// Vue's template compiler takes a tag it does not know as HTML or SVG for a component, so these are typed there too.
declare module "@vue/runtime-core" {
  interface GlobalComponents extends ProgramComponents {
    lottie: FunctionalComponent<SkElements["lottie"]>;
    "sk-surface": FunctionalComponent<SkElements["sk-surface"]>;
    "sk-sticker": FunctionalComponent<SkElements["sk-sticker"]>;
    "sk-editor": FunctionalComponent<SkElements["sk-editor"]>;
  }
}
