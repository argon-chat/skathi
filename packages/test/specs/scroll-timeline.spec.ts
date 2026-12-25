// Scroll-driven animations: a frame draws the values of the scroll position and the layout it
// draws, whatever moved them, and a page at rest draws nothing.

import { afterAll, beforeEach, describe, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/scroll-timeline/src/main.ts",
  window: [900, 700],
  label: "scroll-timeline",
  env: { SK_WINDOW_FOCUS: "never" },
});
afterAll(() => app.close());

const T = 30_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Helpers for the page. `frame` resolves in the next frame, before it draws. */
await app.eval(`Object.assign(globalThis, {
  outcomes: {},
  $: (s) => document.querySelector(s),
  opacity: (s) => Number(getComputedStyle(document.querySelector(s)).opacity),
  shift: (s) => document.querySelector(s).getBoundingClientRect().x,
  frame: () => new Promise((r) => requestAnimationFrame(() => r())),
  // Runs a change in one frame and reads in the next: what the first one drew.
  after: async (change, read) => { await frame(); change(); await frame(); return read(); },
  // Every frame until the position rests: how far the bar is from where the scroll puts it.
  watch: async (start) => {
    const port = $('#port'), seen = new Set(); let off = 0, still = 0, last = -1;
    for (let n = 0; n < 600 && still < 12; n++) {
      await frame();
      const at = port.scrollTop, x = shift('#bar');
      still = at === last ? still + 1 : 0;
      // An input that came in since the last draw has moved the position and is not drawn yet.
      const drawn = start === 'glide' || last < 0 ? [at] : [at, last];
      off = Math.max(off, Math.min(...drawn.map((top) => Math.abs(x - 200 * top / 1700))));
      seen.add(last = at);
    }
    return { off, at: last, seen: seen.size };
  },
}); 0`);

let runs = 0;
/** `eval` does not wait for a promise, so the page keeps the outcome until it is asked for. */
async function run<R>(body: string): Promise<R> {
  const id = ++runs;
  await app.eval(`(async () => { ${body} })().then((ok) => { outcomes[${id}] = { ok: ok ?? null } },
    (e) => { outcomes[${id}] = { error: String(e?.stack ?? e) } }); 0`);
  for (const end = Date.now() + 20_000; Date.now() < end; await sleep(20)) {
    const outcome: { ok?: R; error?: string } | null = await app.eval(`outcomes[${id}] ?? null`);
    if (outcome?.error !== undefined) throw new Error(outcome.error);
    if (outcome) return outcome.ok as R;
  }
  throw new Error("the page did not finish: " + body);
}

beforeEach(async () => {
  await run(`for (const s of ['#port', '#outer', '#inner', '#room', '#strip']) $(s).scrollTop = 0;
    await frame(); await frame();`);
});

describe("the frame that scrolls draws the new value", () => {
  test(
    "from a script",
    async () => {
      const got: [number, number, number][] = await run(`const out = [];
        for (const top of [170, 850, 40, 1700, 0])
          out.push(await after(() => { $('#port').scrollTop = top }, () => [top, shift('#bar'), opacity('#card4')]));
        return out;`);
      for (const [top, x, seen] of got) {
        expect(x).toBeCloseTo((200 * top) / 1700, 1);
        // Card 4 enters at 500 and has left at 1000.
        expect(seen).toBeCloseTo(Math.min(1, Math.max(0, (top - 500) / 500)), 2);
      }
    },
    T,
  );

  test(
    "through a wheel glide, a swipe, the keyboard and the scrollbar",
    async () => {
      type Seen = { off: number; at: number; seen: number };
      const during = async (kind: "glide" | "input", input: () => Promise<unknown>) => {
        const watching: Promise<Seen> = run(`return watch('${kind}')`);
        await input();
        return watching;
      };
      const wheel = await during("glide", () => app.send("wheel", { selector: "#port", dy: 3, lines: true }));
      expect(wheel.at).toBeGreaterThan(0);
      expect(wheel.off).toBeLessThan(0.05);

      const swipe = await during("input", () => app.send("wheel", { selector: "#port", dy: 400 }));
      expect(swipe.at).toBeGreaterThan(wheel.at);
      expect(swipe.off).toBeLessThan(0.05);

      await app.locator("#port").focus();
      const key = await during("glide", () => app.press("End"));
      expect(key.at).toBe(1700);
      expect(key.off).toBeLessThan(0.05);

      const box = await app.locator("#port").boundingBox();
      const x = box.x + box.w - 7;
      const drag = await during("input", async () => {
        await app.send("mouse", { x, y: box.y + box.h - 20, kind: "move" });
        await app.send("mouse", { x, y: box.y + box.h - 20, kind: "down" });
        for (const dy of [40, 90]) await app.send("mouse", { x, y: box.y + box.h - 20 - dy, kind: "move" });
        await app.send("mouse", { x, y: box.y + box.h - 110, kind: "up" });
      });
      expect(drag.at).toBeLessThan(1700);
      expect(drag.off).toBeLessThan(0.05);
    },
    T,
  );

  test(
    "when the layout moves the range in that frame",
    async () => {
      // Card 4 covers 500..1000 of the scroll, 100 further down with a taller card above it.
      const got: number[] = await run(`$('#port').scrollTop = 750; await frame();
        const out = [await after(() => {}, () => opacity('#card4'))];
        out.push(await after(() => { $('#card1').style.height = '300px' }, () => opacity('#card4')));
        out.push(await after(() => { $('#card1').style.height = '' }, () => opacity('#card4')));
        // Half as much to scroll.
        out.push(await after(() => { for (const i of [6, 7, 8, 9]) $('#card' + i).style.display = 'none' }, () => shift('#bar')));
        out.push(await after(() => { for (const i of [6, 7, 8, 9]) $('#card' + i).style.display = '' }, () => shift('#bar')));
        return out;`);
      [0.5, 0.3, 0.5, (200 * 750) / 900, (200 * 750) / 1700].forEach((want, i) => expect(got[i]).toBeCloseTo(want, 1));
    },
    T,
  );

  test(
    "for a box with a layout-transition that another one pushes",
    async () => {
      const got: number[] = await run(`const out = [], y = () => $('#follower').getBoundingClientRect().y;
        for (const top of [850, 1700, 340]) out.push(await after(() => { $('#port').scrollTop = top }, y));
        return out;`);
      [350, 400, 320].forEach((want, i) => expect(got[i]).toBeCloseTo(want, 0));
    },
    T,
  );

  test(
    "for scrollers inside each other",
    async () => {
      // #inner covers 100..600 of #outer, #deep all 300 of #inner.
      const got: number[] = await run(`return after(
        () => { $('#outer').scrollTop = 350; $('#inner').scrollTop = 75 }, () => [opacity('#inner'), opacity('#deep')])`);
      expect(got[0]).toBeCloseTo(0.5, 2);
      expect(got[1]).toBeCloseTo(0.25, 2);
    },
    T,
  );
});

test(
  "a hidden box follows a script, and neither the wheel nor the keyboard",
  async () => {
    const got: number[] = await run(`const box = document.createElement("div"), seen = document.createElement("div");
      const rest = document.createElement("div");
      box.id = "hidden"; box.tabIndex = 0;
      box.style.cssText = "left: 440px; top: 400px; width: 200px; height: 200px; overflow: hidden";
      seen.id = "seen"; seen.style.cssText = "height: 100px; margin-top: 300px; animation: fade linear both; animation-timeline: view()";
      rest.style.cssText = "height: 600px";
      box.append(seen, rest); $("#root").append(box);
      await frame(); await frame();
      const out = [];
      // In view from 100, gone at 400.
      for (const top of [100, 250, 175]) out.push(await after(() => { box.scrollTop = top }, () => opacity("#seen")));
      out.push(seen.getBoundingClientRect().y - box.getBoundingClientRect().y);
      return out;`);
    try {
      [0, 0.5, 0.25, 125].forEach((want, i) => expect(got[i]).toBeCloseTo(want, 2));
      await app.send("wheel", { selector: "#hidden", dy: 100 });
      await app.locator("#hidden").focus();
      await app.press("End");
      await run(`for (let n = 0; n < 5; n++) await frame()`);
      expect(await app.eval(`$("#hidden").scrollTop`)).toBe(175);
      expect(await app.eval(`opacity("#seen")`)).toBeCloseTo(0.25, 2);
    } finally {
      await run(`$("#hidden").remove()`);
    }
  },
  T,
);

test(
  "running animations come back when the preference for less motion goes",
  async () => {
    await run(`const box = document.createElement("div"); box.id = "clocked";
      box.style.cssText = "width: 10px; height: 10px; animation: nudge 1000s linear infinite"; $("#root").append(box);
      $("#port").scrollTop = 750; await frame(); await frame();`);
    const read = () => run<number[]>(`await frame(); await frame(); return [shift("#clocked"), opacity("#card4")]`);
    try {
      expect(await read()).toEqual([expect.closeTo(10, 0), expect.closeTo(0.5, 2)]);
      await app.send("media", { feature: "prefers-reduced-motion", value: "reduce" });
      expect(await read()).toEqual([0, 1]);
      await app.send("media", { feature: "prefers-reduced-motion", value: "no-preference" });
      expect(await read()).toEqual([expect.closeTo(10, 0), expect.closeTo(0.5, 2)]);
    } finally {
      await app.send("media", { feature: "prefers-reduced-motion", value: "system" });
      await run(`$("#clocked").remove()`);
    }
  },
  T,
);

describe("el.animate() on a ScrollTimeline or ViewTimeline", () => {
  /** Runs `body` with `probe`, a new box, and removes the box. */
  const withProbe = <R>(body: string): Promise<R> =>
    run(`const probe = document.createElement("div"); probe.id = "probe"; probe.style.cssText = "width: 10px; height: 10px";
      $("#root").append(probe);
      const page = new ScrollTimeline({ source: $("#port") });
      const to = (top) => after(() => { $("#port").scrollTop = top }, () => {});
      try { ${body} } finally { probe.remove() }`);

  test(
    "draws the value of the scroll position and the layout of the frame",
    async () => {
      const got = await withProbe<[number, number, number][]>(`
        const card = new ViewTimeline({ subject: $("#card4") });
        probe.animate({ transform: ["translateX(0)", "translateX(200px)"] }, { timeline: page });
        probe.animate({ opacity: [0, 1] }, { timeline: card, rangeStart: "entry", rangeEnd: "entry 100%", fill: "both" });
        await frame();
        const out = [], read = () => [shift("#probe"), shift("#bar"), opacity("#probe")];
        for (const top of [170, 550, 1700, 600]) out.push(await after(() => { $("#port").scrollTop = top }, read));
        out.push(await after(() => { $("#card1").style.height = "250px" }, read));
        await after(() => { $("#card1").style.height = "" }, () => {});
        return out;`);
      for (const [x, bar] of got) expect(x).toBeCloseTo(bar, 1);
      // Card 4 enters from 500 to 700, 50 later with a taller card above it.
      [0, 0.25, 1, 0.5, 0.25].forEach((want, i) => expect(got[i]![2]).toBeCloseTo(want, 2));
    },
    T,
  );

  test(
    "places the keyframes that name a range",
    async () => {
      const got = await withProbe<unknown>(`
        const a = probe.animate([
          { offset: "entry 0%", opacity: 0 },
          { offset: { rangeName: "entry", offset: CSS.percent(100) }, opacity: 1 },
          { offset: "exit 0%", opacity: 1 },
          { offset: "exit 100%", opacity: 0 },
        ], { timeline: new ViewTimeline({ subject: $("#card4") }), fill: "both" });
        await a.ready;
        const out = [];
        for (const top of [500, 600, 750, 900, 1000]) { await to(top); out.push(opacity("#probe")); }
        const [first, second] = a.effect.getKeyframes();
        return { out, first: [first.offset.rangeName, String(first.offset.offset), first.computedOffset],
          second: second.computedOffset, thrown: (() => { try {
            probe.animate([{ offset: "nowhere 0%", opacity: 0 }], 1);
          } catch (e) { return e.name } })() };`);
      expect(got).toEqual({
        out: [0, 0.5, 1, 0.5, 0].map((v) => expect.closeTo(v, 2)),
        first: ["entry", "0%", 0],
        second: expect.closeTo(0.4, 4),
        thrown: "TypeError",
      });
    },
    T,
  );

  test(
    "finishes at the end, resumes when the scroll turns back, and pauses, reverses and cancels",
    async () => {
      const got = await withProbe<Record<string, unknown>>(`
        const out = { finishes: 0 };
        const a = probe.animate({ transform: ["translateX(0)", "translateX(200px)"] }, { timeline: page, fill: "both" });
        a.onfinish = () => out.finishes++;
        await a.ready;
        await to(850);
        out.half = [a.playState, String(a.currentTime), a.effect.getComputedTiming().progress];
        await to(1700); await a.finished; await frame(); await frame();
        out.end = [a.playState, String(a.currentTime), out.finishes];
        await to(425); await frame();
        out.resumed = [a.playState, shift("#probe")];
        a.pause(); await a.ready; await to(1275);
        out.paused = [a.playState, shift("#probe")];
        a.play(); await a.ready; await frame();
        out.played = [a.playState, shift("#probe")];
        a.reverse(); await a.ready; await frame();
        out.reversed = [a.playState, shift("#probe")];
        out.listed = probe.getAnimations().includes(a);
        a.cancel(); await frame(); await frame();
        out.cancelled = [a.playState, shift("#probe"), probe.getAnimations().length];
        return out;`);
      expect(got).toEqual({
        finishes: 1,
        half: ["running", "50%", 0.5],
        end: ["finished", "100%", 1],
        resumed: ["running", 50],
        paused: ["paused", 50],
        played: ["running", 150],
        reversed: ["running", 50],
        listed: true,
        cancelled: ["idle", 0, 0],
      });
    },
    T,
  );

  test(
    "waits for something to scroll, and moves between timelines at the same progress",
    async () => {
      const got = await withProbe<unknown[]>(`
        const out = [], cards = document.querySelectorAll(".card");
        const show = (v) => after(() => { for (const c of cards) c.style.display = v }, () => {});
        await show("none");
        const a = probe.animate({ transform: ["translateX(20px)", "translateX(220px)"] }, { duration: 1000, fill: "both", timeline: page });
        let ready = false; a.ready.then(() => { ready = true });
        await frame(); await frame();
        out.push(ready, a.currentTime, shift("#probe"));
        await show(""); await a.ready; await to(850);
        out.push(shift("#probe"));
        a.pause(); await a.ready;
        a.timeline = document.timeline;
        out.push(a.currentTime, a.playState);
        await frame();
        out.push(shift("#probe"));
        return out;`);
      expect(got).toEqual([false, null, 0, 120, 500, "paused", 120]);
    },
    T,
  );
});

test(
  "a sticky subject stays in view for as long as it travels",
  async () => {
    // In view from 100, stuck from 400 for 200, gone at 700.
    const got: number[] = await run(`const out = [];
      for (const top of [100, 400, 550, 700]) out.push(await after(() => { $('#room').scrollTop = top }, () => opacity('#stuck')));
      return out;`);
    [0, 0.5, 0.75, 1].forEach((want, i) => expect(got[i]).toBeCloseTo(want, 2));
  },
  T,
);

test(
  "a subject that follows a scrolled anchor keeps its range",
  async () => {
    // #subject is at 170 of the 1000 in #pane, and #anchor scrolls in a box of its own there.
    const got: number[] = await run(`const pane = document.createElement("div");
      const add = (to, id, style) => {
        const box = document.createElement("div");
        box.id = id; box.style.cssText = style; to.append(box);
        return box;
      };
      pane.id = "pane";
      pane.style.cssText = "left: 440px; top: 400px; width: 200px; height: 200px; overflow-y: scroll; scrollbar-width: none";
      add(pane, "gap", "height: 100px");
      const list = add(pane, "list", "height: 100px; overflow-y: scroll; scrollbar-width: none");
      add(list, "before", "height: 50px");
      add(list, "anchor", "height: 20px; anchor-name: --a");
      add(list, "after", "height: 230px");
      add(pane, "rest", "height: 800px");
      const tip = add(pane, "tip", "position: absolute; position-anchor: --a; top: anchor(bottom); left: 0; width: 50px");
      add(tip, "subject", "height: 40px; animation: fade linear both; animation-timeline: view()");
      $("#root").append(pane);
      await frame(); await frame();
      const y = () => tip.getBoundingClientRect().y - pane.getBoundingClientRect().y, out = [];
      for (const top of [0, 30, 10]) out.push(...await after(() => { list.scrollTop = top }, () => [y(), opacity("#subject")]));
      out.push(...await after(() => { pane.scrollTop = 90 }, () => [y(), opacity("#subject")]));
      pane.remove();
      return out;`);
    [170, 0.125, 140, 0.125, 160, 0.125, 70, 0.5].forEach((want, i) => expect(got[i]).toBeCloseTo(want, 1));
  },
  T,
);

test(
  "events follow the scroll across the range, and there is no effect outside it",
  async () => {
    const got: [string[], number[]] = await run(`animationLog.length = 0; const seen = [];
      for (const top of [850, 1600, 0]) {
        seen.push(await after(() => { $('#port').scrollTop = top }, () => opacity('#ranged')));
        await frame();
      }
      return [[...animationLog], seen];`);
    expect(got[0]).toEqual(["start fade", "end fade", "start fade", "end fade"]);
    expect(got[1]).toEqual([0.5, 1, 1]);
  },
  T,
);

interface Frame {
  build?: { elements: number };
  draw?: { n: number };
  restyle?: { nodes: number };
}
async function trace(action: () => Promise<unknown>, ms = 300): Promise<Frame[]> {
  await app.send("trace", { op: "start" });
  await action();
  await sleep(ms);
  const report: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
  return report.frames;
}
const drawn = (f: Frame) => (f.draw?.n ?? 0) > 0;
/** Waits until nothing draws; `false` if that never comes. A scrollbar fades out 1.2 s after its last use. */
async function rests(): Promise<boolean> {
  for (const end = Date.now() + 15_000; Date.now() < end;) {
    if (!(await trace(async () => {}, 1600)).some(drawn)) return true;
  }
  return false;
}

test(
  "a scroll restyles nothing, can replay the last frame, and a page at rest draws none",
  async () => {
    await run(`$("#port").scrollTop = 700;
      globalThis.scripted = $("#pushed").animate({ transform: ["none", "translateX(40px)"] },
        { timeline: new ScrollTimeline({ source: $("#port") }) });
      await scripted.ready; await frame();`);
    expect(await rests()).toBe(true);

    const port = await trace(() => app.eval(`($('#port').scrollTop = 800, 0)`));
    expect(port.some(drawn)).toBe(true);
    expect(port.filter((f) => (f.restyle?.nodes ?? 0) > 0)).toEqual([]);

    expect(await rests()).toBe(true);
    await app.eval(`(scripted.cancel(), 0)`);
    // #lime is the scroller's own child: it scrolls and animates, then only scrolls.
    for (const [top, dot, lime] of [
      [40, 80, 16],
      [20, 40, 10],
      [10, 20, 10],
    ] as const) {
      const strip = await trace(() => app.eval(`($('#strip').scrollTop = ${top}, 0)`));
      expect(strip.some((f) => drawn(f) && !f.build)).toBe(true);
      expect(await app.eval(`shift('#dot')`)).toBeCloseTo(660 + dot, 1);
      expect(await app.eval(`shift('#lime')`)).toBeCloseTo(660 + lime, 1);
    }
  },
  T,
);

describe("boxes that come and go", () => {
  test(
    "the timeline of a removed box does not follow the next one",
    async () => {
      const got: Record<string, unknown> = await run(`const out = {}, probe = document.createElement("div");
        probe.id = "probe"; $("#root").append(probe);
        const to = (top) => after(() => { $("#passing").scrollTop = top }, () => shift("#probe"));
        scroller.value = 1; await frame(); await frame();
        const first = $("#passing"), id = first.__skId;
        const slide = { transform: ["translateX(0)", "translateX(200px)"] };
        const a = probe.animate(slide, { timeline: new ScrollTimeline({ source: first }), fill: "both" });
        const b = probe.animate({ opacity: [0, 1] }, { timeline: new ViewTimeline({ subject: first.firstChild }), fill: "both" });
        await a.ready;
        out.before = await to(100);
        scroller.value = 0; await frame(); await frame();
        scroller.value = 2; await frame(); await frame();
        out.reused = $("#passing").__skId === id;
        out.after = [await to(150), opacity("#probe"), a.currentTime, b.currentTime, a.timeline.currentTime];
        scroller.value = 0; probe.remove();
        return out;`);
      expect(got).toEqual({ before: 100, reused: true, after: [0, 1, null, null, null] });
    },
    T,
  );

  test(
    "hidden, shown, moved to another scroller and removed",
    async () => {
      const got: Record<string, number> = await run(`const out = {};
        $('#port').scrollTop = 750; await frame();
        out.start = await after(() => {}, () => opacity('#card4'));
        await after(() => { $('#card4').style.display = 'none' }, () => {});
        out.shown = await after(() => { $('#card4').style.display = '' }, () => opacity('#card4'));
        await after(() => { $('#port').style.display = 'none' }, () => {});
        out.orphan = shift('#bar');
        await after(() => { $('#port').style.display = '' }, () => {});
        out.back = await after(() => { $('#port').scrollTop = 850 }, () => shift('#bar'));
        // First in #room: in view from the start, gone at 200.
        const card = $('#card4'), next = card.nextSibling;
        out.moved = await after(() => { $('#room').prepend(card); $('#room').scrollTop = 100 }, () => opacity('#card4'));
        await after(() => { $('#port').insertBefore(card, next) }, () => {});
        out.home = await after(() => { $('#port').scrollTop = 750 }, () => opacity('#card4'));
        return out;`);
      expect(got["start"]).toBeCloseTo(0.5, 2);
      expect(got["shown"]).toBeCloseTo(0.5, 2);
      expect(got["orphan"]).toBe(0);
      expect(got["back"]).toBeCloseTo(100, 1);
      expect(got["moved"]).toBeCloseTo(0.8, 2);
      expect(got["home"]).toBeCloseTo(0.5, 2);
    },
    T,
  );

  test(
    "nothing to scroll is no effect, whatever the fill",
    async () => {
      const got: number[] = await run(`
        const set = (v) => { for (const c of document.querySelectorAll('.card')) c.style.display = v };
        const out = [await after(() => { set('none'); $('#card0').style.display = '' }, () => opacity('#card0'))];
        out.push(await after(() => set(''), () => opacity('#card0')));
        return out;`);
      expect(got[0]).toBe(1);
      expect(got[1]).toBeCloseTo(0.6, 2);
    },
    T,
  );

  test(
    "an animation that moves its own range does not keep the page busy",
    async () => {
      await run(`$('#card3').style.animationName = 'grow'; $('#port').scrollTop = 500; await frame(); await frame();`);
      expect(await rests()).toBe(true);
      await run(`$('#card3').style.animationName = '';`);
      await app.expectNoErrors();
    },
    T,
  );

  const FADE_IN = "from { height: 0; opacity: 0 }";
  const GROW = "from { height: 50px }";
  test.each([
    [
      "view()",
      12,
      `@keyframes fold { ${FADE_IN} } #folder > div { height: 80px; animation: fold linear both; \
      animation-timeline: view(); animation-range: entry }`,
    ],
    [
      "scroll()",
      1,
      `@keyframes fold { ${GROW} } #folder > div { height: 600px; animation: fold linear both; \
      animation-timeline: scroll() }`,
    ],
    ["a ScrollTimeline", 1, "#folder > div { height: 600px }"],
  ])(
    "an animation on %s that leaves nothing to scroll comes to rest",
    async (timeline, count, css) => {
      const script = timeline === "a ScrollTimeline";
      await run(`const sheet = document.createElement("style"), port = document.createElement("div");
        globalThis.folding = sheet; port.id = "folder";
        port.style.cssText = "left: 820px; top: 20px; width: 60px; height: 300px; overflow-y: scroll";
        sheet.textContent = ${JSON.stringify(css)};
        document.head.append(sheet);
        for (let i = 0; i < ${count}; i++) port.append(document.createElement("div"));
        $("#root").append(port);
        if (${script}) port.firstChild.animate({ height: ["50px", "600px"] }, { timeline: new ScrollTimeline({ source: port }) });
        await frame();`);
      try {
        expect(await rests()).toBe(true);
      } finally {
        await run(`$("#folder").remove(); folding.remove()`);
      }
    },
    T,
  );
});
