import type { Details } from "../../details";

export const details: Details = {
  transition: {
    examples: [
      {
        title: "Slide a sidebar open from a toggle",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const expanded = ref(false);
</script>

<template>
  <nav class="sidebar" :class="{ expanded }">
    <button class="toggle" @click="expanded = !expanded">Menu</button>
  </nav>
</template>

<style scoped>
.sidebar {
  width: 56px;
  background-color: #202124;
  transition: width 200ms ease-in-out, background-color 200ms ease-in-out;
}
.sidebar.expanded {
  width: 240px;
  background-color: #303134;
}
</style>`,
      },
      {
        title: "Expand an accordion panel",
        lang: "css",
        code: `.panel-body {
  max-height: 0px;
  padding: 0px 16px;
  overflow: hidden;
  transition: max-height 250ms ease-out, padding 250ms ease-out;
}
.panel[data-open] .panel-body {
  max-height: 320px;
  padding: 12px 16px;
}`,
        note: "This rule animates between two pixel limits. To animate `height` from a length to `auto`, set `interpolate-size: allow-keywords`.",
      },
      {
        title: "Lift a card on hover",
        lang: "css",
        code: `.card {
  transform: translateY(0px);
  background-color: #ffffff;
  transition: transform 150ms ease-out, background-color 150ms ease-out;
}
.card:hover {
  transform: translateY(-2px);
  background-color: #f8f9fa;
}`,
        note: "The `transition` sits on the base rule; the `:hover` rule only changes the values.",
      },
    ],
    edgeCases: [
      "`transition: opacity var(--duration) linear` and transition longhands use the custom properties computed for each element.",
      "Declare `transition` on the base rule. A `transition` inside a `:hover`, `:focus` or other state rule is ignored, with an advisory in `sk dev`.",
      "An element's first style never transitions: a node mounted with a `transition` starts at its declared values. Change a class or a style after mount to animate.",
      "With the default `interpolate-size: numeric-only`, a change between a length and `auto` snaps. Set `interpolate-size: allow-keywords` to animate it.",
      "A change from a pixel width to a percentage snaps with an advisory. A change between pixel and rem endpoints also snaps if they retain different units and both are nonzero.",
      "A property outside the animated set, such as `filter` or `box-shadow`, snaps; naming it in `transition` gives an advisory.",
      "When the OS asks for reduced motion, every transition snaps to its end value and no `transitionend` fires.",
    ],
  },
  "transition-property": {
    examples: [
      {
        title: "Animate a chip's colours and let its size snap",
        lang: "css",
        code: `.chip {
  transition-property: background-color, color, border-color;
  transition-duration: 120ms;
  transition-timing-function: ease-out;
}
.chip.selected {
  background-color: #e8f0fe;
  color: #1967d2;
  border-color: #1967d2;
  padding: 4px 14px;
}`,
        note: "The padding change snaps because `padding` is not in the list.",
      },
    ],
    edgeCases: [
      "Shorthand names expand to their longhands: `padding` covers the four sides, `border-radius` the four corners, `gap` both gaps, `border` the colour and the four widths, and `margin-inline` or `padding-block` their two physical sides.",
      "`all` covers every interpolated property except `--shading`; name `--shading` in the list to animate it.",
      "When a property is listed twice, or after `all`, the last entry's timing wins.",
      "Narrowing the list while a transition runs stops the dropped properties at their end values, and removing `transition` stops all of them. No `transitionend` fires for a stopped property.",
      "Colours interpolate premultiplied in sRGB, so a fade in from `transparent` keeps the target hue instead of passing through grey.",
    ],
  },
  "transition-duration": {
    examples: [
      {
        title: "Show a toast faster than it hides",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const visible = ref(false);
</script>

<template>
  <button @click="visible = !visible">Notify</button>
  <div class="toast" :class="{ visible }">Draft saved</div>
</template>

<style scoped>
.toast {
  opacity: 0;
  transition: opacity 400ms ease-in;
}
.toast.visible {
  opacity: 1;
  transition-duration: 150ms;
}
</style>`,
        note: "The duration comes from the style being changed to, so the toast appears in 150 ms and fades out over 400 ms.",
      },
    ],
    edgeCases: [
      "Lists cycle against `transition-property`: with three properties and `100ms, 200ms`, the third property gets `100ms`.",
      "`transition-duration` with no `transition-property` transitions `all`.",
      "A duration and a delay that add up to zero or less change the value at once, without a `transitionend`.",
      "`transitionend` reports the duration in seconds as `elapsedTime`, without the delay. It fires once per longhand, so `transition: padding` gives four events, each with its own `propertyName`.",
      "`transitionend` bubbles, so a listener on a list hears its rows' transitions; check `event.target`. `transitionrun`, `transitionstart` and `transitioncancel` are not fired.",
    ],
  },
  "transition-timing-function": {
    examples: [
      {
        title: "Pop a badge in with an overshoot",
        lang: "css",
        code: `.badge {
  transform: scale(0);
  opacity: 0;
  transition: transform 300ms cubic-bezier(0.34, 1.56, 0.64, 1), opacity 150ms linear;
}
.badge.shown {
  transform: scale(1);
  opacity: 1;
}`,
        note: "The curve's second control point is above 1, so the badge grows past full size and settles back.",
      },
    ],
    edgeCases: [
      "An easing that overshoots carries `transform` and lengths past their end value and back, while `opacity` and colour channels are clamped to their valid range.",
      "`cubic-bezier()` x values outside 0 to 1 are clamped into that range, with an advisory.",
    ],
  },
  "transition-delay": {
    examples: [
      {
        title: "Show a tooltip only after the pointer rests",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const shown = ref(false);
</script>

<template>
  <span class="anchor" @mouseenter="shown = true" @mouseleave="shown = false">
    Sync status
    <span class="tooltip" :class="{ shown }">Last synced 2 minutes ago</span>
  </span>
</template>

<style scoped>
.tooltip {
  opacity: 0;
  transition: opacity 120ms ease-out;
}
.tooltip.shown {
  opacity: 1;
  transition-delay: 500ms;
}
</style>`,
        note: "The delay is on `.shown` only, so the tooltip waits before it appears and starts hiding at once.",
      },
    ],
    edgeCases: [
      "The old value stays on screen during the delay. With a `0s` duration, it holds for the delay and then jumps to the end value.",
      "If the value changes back before the delay ends, nothing moves: the pending transition is dropped.",
    ],
  },
  "transition-behavior": {
    edgeCases: [
      "Each entry of a transition list can allow discrete values. A later matching entry controls the property.",
      "A transition to display: none leaves the box in layout through the end of its active duration.",
    ],
  },
  animation: {
    examples: [
      {
        title: "Spin a loading indicator",
        lang: "css",
        code: `@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
.spinner {
  width: 20px;
  height: 20px;
  border-radius: 10px;
  border: 2px solid #dadce0;
  border-top-color: #1a73e8;
  animation: spin 800ms linear infinite;
}`,
      },
      {
        title: "Fade a panel in while it rises",
        lang: "css",
        code: `@keyframes fade-in {
  from {
    opacity: 0;
  }
}
@keyframes rise {
  from {
    transform: translateY(8px);
  }
}
.panel {
  animation: fade-in 200ms ease-out, rise 300ms ease-out;
}`,
        note: "Each animation in the list runs on its own clock, so the fade ends before the movement does.",
      },
    ],
    edgeCases: [
      "When the OS asks for reduced motion, CSS animations do not start and fire no events. Turning the setting on cancels running ones with `animationcancel`; turning it off starts them again.",
      "`display: none` on the element or an ancestor cancels its animations with `animationcancel`; showing it again starts them from the beginning.",
      "An animation with a `0s` duration and no delay never runs: neither `animationstart` nor `animationend` fires.",
      "Skathi fires `animationstart`, `animationend` and `animationcancel`, and they bubble; `animationiteration` is not fired.",
      "Once `animationend` has fired, removing the animation fires no `animationcancel`.",
    ],
  },
  "animation-name": {
    examples: [
      {
        title: "Shake a field after a failed save",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";
import { saveDraft } from "../drafts";

const failed = ref(false);

async function save() {
  failed.value = !(await saveDraft());
}
</script>

<template>
  <input class="title" :class="{ shake: failed }" @animationend="failed = false" />
  <button @click="save">Save</button>
</template>

<style scoped>
@keyframes shake {
  25% { transform: translateX(-6px); }
  75% { transform: translateX(6px); }
}
.title.shake {
  animation: shake 240ms ease-in-out;
}
</style>`,
        note: "Clearing the class on `animationend` removes the name, so the next failure adds it back and the shake starts again.",
      },
      {
        title: "Swap enter and exit animations by state",
        lang: "css",
        code: `@keyframes slide-in {
  from { transform: translateX(100%); }
}
@keyframes slide-out {
  to { transform: translateX(100%); }
}
.drawer[data-state="open"] {
  animation: slide-in 200ms ease-out;
}
.drawer[data-state="closed"] {
  animation: slide-out 160ms ease-in forwards;
}`,
        note: "A new name at the same position in the list starts a new animation, so each state change plays its own.",
      },
    ],
    edgeCases: [
      "Only a new name at a position in the list restarts an animation; changing its other longhands keeps it running.",
      "A name with no matching `@keyframes` runs nothing and gives an advisory in `sk dev`.",
      "`@keyframes` inside `@media` exist only in windows where the query matches; a popout is checked against its own viewport.",
      "`animation-name: none` cancels the running animations and fires `animationcancel` for each one that has not ended.",
    ],
  },
  "animation-duration": {
    examples: [
      {
        title: "Run one keyframes block at two speeds",
        lang: "css",
        code: `@keyframes bounce {
  to {
    transform: translateY(-4px);
  }
}
.typing-dot {
  animation: bounce 400ms ease-in-out infinite alternate;
}
.typing-dot.idle {
  animation-duration: 1200ms;
}`,
      },
    ],
    edgeCases: [
      "Changing the duration of a running animation keeps its start time, so it jumps to the point that the elapsed time reaches under the new duration.",
      "A lone `animation-duration` in another rule or an inline style changes the animation already declared instead of replacing the list.",
    ],
  },
  "animation-timing-function": {
    examples: [
      {
        title: "Ease each leg of a bounce separately",
        lang: "css",
        code: `@keyframes drop {
  0% {
    transform: translateY(-40px);
    animation-timing-function: ease-in;
  }
  60% {
    transform: translateY(0px);
    animation-timing-function: ease-out;
  }
  80% {
    transform: translateY(-8px);
    animation-timing-function: ease-in;
  }
  100% {
    transform: translateY(0px);
  }
}
.badge {
  animation: drop 600ms both;
}`,
        note: "Each keyframe's easing shapes the segment from it to the next keyframe that sets the same property.",
      },
    ],
    edgeCases: [
      "The easing shapes each segment between two keyframes, not the whole cycle: with `ease` and keyframes at `0%`, `50%` and `100%`, the value eases in and out twice per cycle.",
      "Inside `@keyframes`, `animation-timing-function` applies to the segment that starts at that keyframe; a keyframe without one uses the element's `animation-timing-function`.",
    ],
  },
  "animation-iteration-count": {
    examples: [
      {
        title: "Flash a row three times after it updates",
        lang: "css",
        code: `@keyframes flash {
  50% {
    background-color: #fef7e0;
  }
}
.row.updated {
  animation: flash 600ms ease-in-out 3;
}`,
      },
    ],
    edgeCases: [
      "A fractional count stops part-way through a cycle: `1.5` with `forwards` holds the point halfway through the keyframes.",
      "With `infinite`, `animationend` never fires.",
    ],
  },
  "animation-direction": {
    examples: [
      {
        title: "Breathe a recording indicator in and out",
        lang: "css",
        code: `@keyframes breathe {
  from {
    opacity: 0.4;
  }
  to {
    opacity: 1;
  }
}
.rec-dot {
  animation: breathe 1.2s ease-in-out infinite alternate;
}`,
        note: "`alternate` plays every second cycle backwards, so the dot fades out as smoothly as it fades in.",
      },
    ],
    edgeCases: [
      "With `alternate` and an even iteration count, the animation ends on its `from` keyframe, and `forwards` holds that value.",
      "With `reverse`, a `backwards` fill shows the `to` keyframe during the delay.",
    ],
  },
  "animation-fill-mode": {
    examples: [
      {
        title: "Keep a toast where its entrance ends",
        lang: "css",
        code: `@keyframes toast-in {
  from {
    transform: translateY(16px);
    opacity: 0;
  }
  to {
    transform: translateY(0px);
    opacity: 1;
  }
}
.toast {
  opacity: 0;
  animation: toast-in 250ms ease-out 100ms both;
}`,
        note: "`both` shows the `from` keyframe during the 100 ms delay and keeps the `to` keyframe after the end, over the toast's own `opacity: 0`.",
      },
    ],
    edgeCases: [
      "`forwards` holds, for each property, the last keyframe that sets it; a property with no `100%` keyframe ends on the element's own value.",
      "A lone `animation-fill-mode` in another rule or an inline style changes the animation already declared instead of replacing the list.",
    ],
  },
  "animation-play-state": {
    examples: [
      {
        title: "Pause a sync spinner from a button",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const syncing = ref(true);
</script>

<template>
  <button @click="syncing = !syncing">{{ syncing ? "Pause sync" : "Resume sync" }}</button>
  <div class="sync-icon" :style="{ animationPlayState: syncing ? 'running' : 'paused' }" />
</template>

<style scoped>
@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
.sync-icon {
  width: 16px;
  height: 16px;
  animation: spin 1s linear infinite;
}
</style>`,
      },
    ],
    edgeCases: [
      "Resuming continues from where the animation paused; the time spent paused does not count.",
      "A lone `animation-play-state` in an inline style or another rule pauses the animation the stylesheet declared instead of replacing it.",
    ],
  },
  "animation-delay": {
    examples: [
      {
        title: "Stagger list items as they enter",
        lang: "vue",
        code: `<script setup lang="ts">
defineProps<{ results: { id: string; title: string }[] }>();
</script>

<template>
  <ul class="results">
    <li v-for="(result, i) in results" :key="result.id" class="result" :style="{ animationDelay: i * 40 + 'ms' }">
      {{ result.title }}
    </li>
  </ul>
</template>

<style scoped>
@keyframes fade-up {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
}
.result {
  animation: fade-up 200ms ease-out backwards;
}
</style>`,
        note: "`backwards` holds each row at the `from` keyframe while it waits, so later rows do not show before their turn.",
      },
    ],
    edgeCases: [
      "`animationstart` fires when the delay ends, not when the animation is applied.",
      "`elapsedTime` on `animationstart`, `animationend` and `animationcancel` excludes the delay.",
    ],
  },
  "animation-timeline": {
    examples: [
      {
        title: "Show how much of an article has been read",
        lang: "vue",
        code: `<template>
  <div class="reader">
    <div class="progress" />
    <article class="article">
      <slot />
    </article>
  </div>
</template>

<style scoped>
@keyframes fill {
  from {
    transform: scaleX(0);
  }
  to {
    transform: scaleX(1);
  }
}
.reader {
  position: relative;
  height: 100%;
  timeline-scope: --article;
}
.article {
  height: 100%;
  overflow-y: auto;
  scroll-timeline: --article;
}
.progress {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  height: 3px;
  background-color: #1a73e8;
  transform-origin: left;
  animation: fill linear;
  animation-timeline: --article;
}
</style>`,
        note: "The bar is beside the scroll container, not inside it, so their common parent scopes the name.",
      },
      {
        title: "Reveal cards as they scroll into view",
        lang: "css",
        code: `@keyframes reveal {
  from {
    opacity: 0;
    transform: translateY(24px);
  }
}
.card {
  animation: reveal linear both;
  animation-timeline: view();
  animation-range: entry 10% cover 40%;
}
@media (prefers-reduced-motion: reduce) {
  .card {
    animation: none;
  }
}`,
      },
    ],
    edgeCases: [
      "The animation spans its `animation-range` whatever its duration and delay, split into its iterations. An infinite count holds the last keyframe.",
      "A container with nothing to scroll has an inactive timeline, and so does a name nobody declares. The animation then has no effect, whatever its fill mode.",
      "At the two ends of the timeline the first and last keyframes apply without a fill mode. An `animation-range` that ends earlier needs `both`, `forwards` or `backwards` to hold them.",
      "The visible area is the padding box less `scroll-padding`; insets in `view()` and `view-timeline-inset` replace the padding. Transforms do not move the subject on its timeline, `position: sticky` does.",
      "A paused animation keeps its progress while the box scrolls, and jumps to the scroll position when it resumes.",
      "`spring()` spreads its whole curve, settling included, over the range or the keyframe interval: there is no time to take a speed from, so it always ends on its keyframe.",
      "`animationstart` and `animationend` fire each time the scroll crosses the range, in either direction, with an `elapsedTime` of 0.",
      "An animation that changes the layout can move its own range. Skathi lays such a frame out twice at most and stops following after a few frames.",
      "With reduced motion on in the system settings, CSS animations do not run, these included.",
      "A box with `overflow: hidden` has a timeline too. Only a script scrolls it, and only while an animation follows it: `scrollTop` stays `0` in any other hidden box.",
      "`element.animate()` takes a `ScrollTimeline` or a `ViewTimeline` for the same from script.",
    ],
  },
  "animation-range": {
    examples: [
      {
        title: "Fade a card in as it enters and out as it leaves",
        lang: "css",
        code: `@keyframes in-and-out {
  entry 0% {
    opacity: 0;
  }
  entry 100% {
    opacity: 1;
  }
  exit 0% {
    opacity: 1;
  }
  exit 100% {
    opacity: 0;
  }
}
.card {
  animation: in-and-out linear both;
  animation-timeline: view();
}`,
      },
      {
        title: "Shrink a header over the first 120 pixels",
        lang: "css",
        code: `@keyframes shrink {
  to {
    transform: scale(0.8);
  }
}
.header {
  animation: shrink linear both;
  animation-timeline: scroll(root);
  animation-range: 0px 120px;
}`,
      },
    ],
    edgeCases: [
      "`entry` alone is `entry 0% entry 100%`; `entry exit` is `entry 0% exit 100%`.",
      "`entry` runs from the first pixel in view until the element is fully in view, or fills the visible area when it is taller. `entry-crossing` always runs until its end edge is in.",
      "On a `scroll()` timeline, which has no such parts, a name stands for the whole scroll, and keyframes with a name are left out.",
      '`element.animate()` takes `rangeStart` and `rangeEnd`. A keyframe of a script names a range in its `offset`: `"entry 0%"` or `{ rangeName: "entry", offset: CSS.percent(0) }`.',
    ],
  },
  "scroll-timeline": {
    examples: [
      {
        title: "Tie a sticky header's shadow to the list below it",
        lang: "css",
        code: `@keyframes lift {
  to {
    box-shadow: 0px 2px 8px rgb(0 0 0 / 0.2);
  }
}
.pane {
  timeline-scope: --messages;
}
.messages {
  overflow-y: auto;
  scroll-timeline: --messages;
}
.pane-header {
  animation: lift linear both;
  animation-timeline: --messages;
  animation-range: 0px 24px;
}`,
      },
    ],
    edgeCases: [
      "The name is looked up on the animated element, then on its ancestors. When several boxes under a `timeline-scope` declare it, the last one in the document answers.",
      "On one element a scroll timeline wins over a view timeline of the same name, and a later name over an earlier one.",
    ],
  },
  "timeline-scope": {
    edgeCases: [
      "The root element looks up every name, so a name that is unique in the document needs no `timeline-scope`. Declare one where a component can appear more than once.",
      "A name inside a `timeline-scope` is not visible outside it.",
    ],
  },
  "animation-composition": {
    edgeCases: [
      "An `animation-composition` declaration is dropped with an advisory, and `CSS.supports()` returns `false` for it.",
      'In `element.animate()`, `composite: "add"` and `"accumulate"` give an advisory; the timing, promises and events still run.',
    ],
  },
  "easing-functions": {
    examples: [
      {
        title: "Blink a text caret",
        lang: "css",
        code: `@keyframes blink {
  50% {
    opacity: 0;
  }
}
.caret {
  width: 1px;
  height: 16px;
  background-color: #202124;
  animation: blink 1s step-end infinite;
}`,
        note: "`step-end` holds each keyframe until the next one, so the caret switches instead of fading.",
      },
      {
        title: "Open a bottom sheet on a CSS curve from script",
        lang: "ts",
        code: `const sheet = document.querySelector<HTMLElement>(".bottom-sheet")!;

sheet.animate([{ transform: "translateY(100%)" }, { transform: "translateY(0px)" }], {
  duration: 280,
  easing: "cubic-bezier(0.2, 0, 0, 1)",
});`,
      },
    ],
    edgeCases: [
      "`step-start` is `steps(1, jump-start)` and `step-end` is `steps(1, jump-end)`.",
      "`steps(1, jump-none)` is invalid CSS; Skathi runs it as `steps(2, jump-none)` and gives an advisory.",
      '`CSS.supports("animation-timing-function", "linear(0, 1)")` returns `false`, and `element.animate()` throws a `TypeError` for a `linear()` easing. Test for it before you use one.',
    ],
  },
  "layout-transition": {
    examples: [
      {
        title: "Let a list glide into its new order",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const tracks = ref(["Intro", "Verse", "Chorus", "Outro"]);
</script>

<template>
  <button @click="tracks = [...tracks].reverse()">Reverse</button>
  <ul>
    <li v-for="track in tracks" :key="track" class="track">{{ track }}</li>
  </ul>
</template>

<style scoped>
.track {
  layout-transition: 400ms spring(0.2);
}
</style>`,
        note: "The `:key` is what keeps an element with its item. Without it the text changes places and no element moves.",
      },
      {
        title: "Grow a card without squeezing its text",
        lang: "css",
        code: `.card {
  width: 200px;
  overflow: hidden;
  border-radius: 12px;
  layout-transition: 250ms ease-out;
}
.card.open {
  width: 420px;
}`,
        note: "The text is laid out for 420px at once, and `overflow: hidden` uncovers it as the card grows.",
      },
      {
        title: "Turn it off on request",
        lang: "css",
        code: `@media (prefers-reduced-motion: reduce) {
  .track {
    layout-transition: none;
  }
}`,
      },
    ],
    edgeCases: [
      "While the window is resized, and for 150 ms after, elements follow the layout directly, so a page does not trail behind its window. A move that is already running keeps its distance to the new place.",
      "While a `transition` or `animation` changes the layout around the element, inside it or of the element itself, the element follows that motion frame by frame instead of chasing it. A panel that opens inside a card takes the card and the cards after it along; what the motion does not reach still moves on its own.",
      "Rows added above the view of a scroll container stay where they are when the same update corrects `scrollTop`.",
      "A box that a script changes on every frame, such as a pane under a dragged splitter, starts a new move each time and trails the pointer. Set `layout-transition: none` during the drag.",
      "Differences of up to one device pixel are applied at once.",
      "An element that a script inserts, measures and positions before the next frame appears at its final place.",
      "To know the final box right after a change, read `offsetLeft`, `offsetTop`, `offsetWidth` and `offsetHeight`: `getBoundingClientRect()` still reports where the element is drawn.",
      "Do not combine it with a View Transition on the same element: both would animate the move. Set `layout-transition: none` on an element that has a `view-transition-name`.",
      "Children without a `layout-transition` keep their final place in the box, so centred content moves with the box's origin and not with its growing centre.",
      "When the system asks for reduced motion, elements take their place at once, like transitions.",
    ],
  },
  "function-spring": {
    examples: [
      {
        title: "Open and close a panel that can change its mind",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";

const open = ref(false);
</script>

<template>
  <button @click="open = !open">Details</button>
  <aside class="panel" :class="{ open }">Details</aside>
</template>

<style scoped>
.panel {
  width: 280px;
  transform: translateX(-280px);
  transition: transform 400ms spring();
}
.panel.open {
  transform: translateX(0px);
}
</style>`,
        note: "Clicking again halfway turns the panel around smoothly: it slows down, stops and comes back instead of starting from a standstill.",
      },
      {
        title: "Let a badge bounce and turn the motion off on request",
        lang: "css",
        code: `.badge {
  transform: scale(0);
  transition: transform 300ms spring(0.4);
}
.badge.shown {
  transform: scale(1);
}
@media (prefers-reduced-motion: reduce) {
  .badge {
    transition: none;
  }
}`,
      },
      {
        title: "Give a spring by its mass, stiffness and damping",
        lang: "css",
        code: `.sheet {
  transition: transform spring(1 170 26);
}`,
        note: "The duration follows from the spring, so none is written, and one that is written is ignored.",
      },
    ],
    edgeCases: [
      "`spring()` with a duration of `0s`, or without one, changes the value at once, like any other timing function. Only `spring(<mass> <stiffness> <damping>)` needs no duration.",
      "A `spring()` that interrupts a transition with another timing function takes over the speed that curve had at that moment. The other way round, a `cubic-bezier()` starts from the value on screen at its own speed.",
      "A new target with a `transition-delay` starts from rest, since the value stands still during the delay. A changed `transition-duration` or spring applies from the next change of the value.",
      "A bounce passes the target where the property allows it. Opacity, colour channels, sizes, padding, border widths and radii stop at the end of their range.",
      '`animation: slide 400ms spring(0.3)` and `element.animate(…, { duration: 400, easing: "spring(0.3)" })` run each iteration until the spring settles, so it lasts longer than 400 ms, and `getComputedTiming().duration` is that longer time. On a single keyframe, the spring settles within the time to the next one.',
      "`transitionend` reports the time the spring took as `elapsedTime`. A spring that would ring for longer than a minute ends there.",
      "A bounce of 1 or more, a mass, stiffness or damping of 0 or less and numbers separated by commas make the declaration invalid, with an advisory in `sk dev` and `sk check`.",
    ],
  },
  "feature-web-animations": {
    examples: [
      {
        title: "Shake a field when validation fails",
        lang: "ts",
        code: `function shake(field: HTMLElement) {
  field.animate(
    [
      { transform: "translateX(0px)" },
      { transform: "translateX(-6px)" },
      { transform: "translateX(6px)" },
      { transform: "translateX(0px)" },
    ],
    { duration: 240, easing: "ease-in-out" },
  );
}`,
      },
      {
        title: "Fade a toast out, then remove it",
        lang: "ts",
        code: `async function dismiss(toast: HTMLElement) {
  const fade = toast.animate({ opacity: [1, 0] }, { duration: 180, fill: "forwards" });
  try {
    await fade.finished;
  } catch {
    return;
  }
  toast.remove();
}`,
        note: "If another part of the app calls `fade.cancel()`, `finished` rejects and the toast stays.",
      },
      {
        title: "Keep a panel's end position after the animation",
        lang: "ts",
        code: `async function slideIn(panel: HTMLElement) {
  const slide = panel.animate(
    { transform: ["translateX(-240px)", "translateX(0px)"] },
    { duration: 200, easing: "ease-out", fill: "forwards" },
  );
  await slide.finished;
  slide.commitStyles();
  slide.cancel();
}`,
        note: "`commitStyles()` writes the end value into the inline style, so cancelling the filling animation changes nothing on screen.",
      },
    ],
    edgeCases: [
      "`cancel()` removes the effect at once and rejects `finished` with an `AbortError` `DOMException`; catch it wherever you await `finished`.",
      "`getAnimations()` lists only animations started from script; CSS animations and transitions have no `Animation` objects.",
      "`finished` settles, and `finish` fires, one frame after the frame that reaches the end; a filling animation paints its end value in between.",
      "Keyframes for a property Skathi does not interpolate, such as `filter`, give an advisory and change at the end; timing, promises and events still run.",
      'Reduced motion stops CSS transitions and animations but not `element.animate()`; check `matchMedia("(prefers-reduced-motion: reduce)")` before you start one.',
    ],
  },
  "feature-view-transitions": {
    examples: [
      {
        title: "Cross-fade a theme switch",
        lang: "vue",
        code: `<script setup lang="ts">
import { nextTick, ref } from "vue";

const dark = ref(false);

function toggleTheme() {
  document.startViewTransition(async () => {
    dark.value = !dark.value;
    await nextTick();
  });
}
</script>

<template>
  <main class="app" :class="{ dark }">
    <button @click="toggleTheme">Toggle theme</button>
  </main>
</template>`,
        note: "Awaiting `nextTick()` resolves the update callback after Vue has patched the DOM, so the new state is the one captured.",
      },
      {
        title: "Focus the search field once the transition ends",
        lang: "ts",
        code: `async function openSearch(showSearch: () => Promise<void>) {
  const transition = document.startViewTransition(showSearch);
  await transition.finished;
  document.querySelector<HTMLInputElement>("#search")?.focus();
}`,
      },
    ],
    edgeCases: [
      "While a transition runs, an overlay covers the window and takes every pointer event; clicks reach the page again when it ends.",
      "Starting a second transition skips the first: its `ready` rejects with `AbortError`, its update still runs and its `finished` resolves.",
      "An update callback that throws or rejects rejects `updateCallbackDone`, `ready` and `finished` with its reason. One that has not settled after 4 seconds aborts the transition with a `TimeoutError`.",
      "While `document.hidden` is true, as in a minimized window, a transition is skipped at once: the update runs and `ready` rejects with `InvalidStateError`. Minimizing the window mid-transition skips it the same way.",
      "With reduced motion on, the transition captures both states and finishes without animating.",
    ],
  },
  "view-transition-name": {
    examples: [
      {
        title: "Move task rows to their new order",
        lang: "vue",
        code: `<script setup lang="ts">
import { nextTick, ref } from "vue";

const tasks = ref([
  { id: "a1", title: "Review pull request", done: false },
  { id: "b2", title: "Update changelog", done: false },
]);

function toggleDone(id: string) {
  document.startViewTransition(async () => {
    const task = tasks.value.find((t) => t.id === id)!;
    task.done = !task.done;
    tasks.value.sort((a, b) => Number(a.done) - Number(b.done));
    await nextTick();
  });
}
</script>

<template>
  <ul class="tasks">
    <li v-for="task in tasks" :key="task.id" :style="{ viewTransitionName: 'task-' + task.id }" @click="toggleDone(task.id)">
      {{ task.title }}
    </li>
  </ul>
</template>`,
        note: "Each row needs a name of its own; the group then animates the row from its old position to its new one.",
      },
    ],
    edgeCases: [
      'Two rendered elements with the same name skip the transition: `ready` rejects with `InvalidStateError` ("Unexpected duplicate view-transition-name") and the update still runs.',
      "An element with `display: none`, or inside one, is not captured, so one name can move from a hidden element to a shown one between the two states.",
      "The root element is captured as `root` unless you give it `view-transition-name: none`.",
      "`auto` names an element by its `id` attribute, or by a generated name when it has none; `match-element` always generates one per element.",
    ],
  },
  "view-transition-class": {
    examples: [
      {
        title: "Time every card's move with one rule",
        lang: "css",
        code: `.card {
  view-transition-class: card;
}
::view-transition-group(*.card) {
  animation-duration: 350ms;
  animation-timing-function: ease-out;
}`,
        note: "Each card still needs its own `view-transition-name`; the class only groups them for styling.",
      },
    ],
  },
  "pseudo-active-view-transition": {
    examples: [
      {
        title: "Ignore clicks while a transition runs",
        lang: "css",
        code: `:root:active-view-transition .task-list {
  pointer-events: none;
}`,
      },
    ],
  },
  "pseudo-active-view-transition-type": {
    examples: [
      {
        title: "Slide in the direction of navigation",
        lang: "ts",
        code: `function go(page: string, direction: "forward" | "back") {
  document.startViewTransition({
    update: () => router.push(page),
    types: [direction],
  });
}`,
        note: "A rule such as `:root:active-view-transition-type(back)::view-transition-new(root)` then picks the slide for each direction.",
      },
    ],
  },
  "pseudo-view-transition": {
    examples: [
      {
        title: "Slow the default cross-fade",
        lang: "css",
        code: `::view-transition-group(*) {
  animation-duration: 400ms;
  animation-timing-function: ease-in-out;
}`,
        note: "Timing set on a group carries to its image pair and its old and new images unless they set their own.",
      },
      {
        title: "Slide the old page out and the new one in",
        lang: "css",
        code: `@keyframes slide-out {
  to {
    transform: translateX(-40px);
    opacity: 0;
  }
}
@keyframes slide-in {
  from {
    transform: translateX(40px);
    opacity: 0;
  }
}
::view-transition-old(root) {
  animation: slide-out 220ms ease-in both;
}
::view-transition-new(root) {
  animation: slide-in 220ms ease-out both;
}`,
      },
    ],
    edgeCases: [
      "By default each group animates its size and position over `0.25s` with `animation-fill-mode: both`, `-old()` fades out and `-new()` fades in.",
      "An element present in only one state has only that image: a new element gets a `::view-transition-new()` and no `-old()`.",
      "A view transition pseudo-element selector that Skathi cannot compile drops its rule, with an advisory.",
    ],
  },
  "at-view-transition": {
    edgeCases: ['`@view-transition` is ignored, with an "at-rule ignored" advisory in `sk dev`.'],
  },
};
