import { createApp, h, nextTick, ref } from "@skathi-native/runtime";
import "./fonts.css";

const dom = document;

const TEXT = "WWWWiiii";
const fonts = dom.fonts;

const events: string[] = [];
const results: Record<string, unknown> = {};
const showLate = ref(false);
const showScript = ref(false);
const showJoined = ref(false);
const face = (family: string) => [...fonts].find((f) => f.family === family);
const widthOf = (id: string) => dom.getElementById(id)!.getBoundingClientRect().width;
for (const type of ["loading", "loadingdone", "loadingerror"]) {
  fonts.addEventListener(type, (e: Event) =>
    events.push(`${type}:${[...(e as FontFaceSetLoadEvent).fontfaces].map((f) => f.family).join(",")}`),
  );
}

const scenarios: Record<string, () => Promise<unknown>> = {
  // The text comes with its scenario: a family no face declares within 2 s of its first text is advised as missing.
  async script() {
    const buf = await (await fetch!("/src/fonts/PressStart2P-Regular.ttf")).arrayBuffer();
    showScript.value = true;
    await nextTick();
    const fallback = widthOf("script");
    const face = new FontFace("SK Script", buf);
    const first = face.status;
    await face.loaded;
    fonts.add(face);
    return {
      fallback,
      first,
      status: face.status,
      has: fonts.has(face),
      size: fonts.size,
      check: fonts.check("16px 'SK Script'"),
    };
  },
  async check() {
    const tengwar = await fonts.load("16px 'SK Tengwar'", "");
    return {
      pixel: fonts.check("16px 'SK Pixel'"),
      tengwarPua: fonts.check("16px 'SK Tengwar'", ""),
      loaded: tengwar.map((f) => `${f.family}:${f.status}:${f.unicodeRange}`),
      system: fonts.check("16px serif"),
      bad: (() => {
        try {
          fonts.check("SK Pixel");
          return "no throw";
        } catch (e) {
          return (e as Error).name;
        }
      })(),
    };
  },
  async joined() {
    const buf = await (await fetch!("/src/fonts/PressStart2P-Regular.ttf")).arrayBuffer();
    showJoined.value = true;
    await nextTick();
    const fallback = widthOf("joined");
    const face = new FontFace("SK Joined", buf);
    await face.loaded;
    fonts.add(face);
    return { fallback, status: face.status };
  },
  async late() {
    const late = face("SK Late")!;
    const before = late.status;
    showLate.value = true;
    await nextTick();
    const fallback = widthOf("late");
    await late.loaded;
    return { before, fallback, status: late.status, unused: face("SK Unused")!.status };
  },
  async missing() {
    const face = new FontFace("SK Missing", "url(/src/fonts/nope.ttf)");
    fonts.add(face);
    try {
      await face.load();
      return "loaded?";
    } catch (e) {
      return { name: (e as Error).name, status: face.status };
    }
  },
};
const run = (name: string) => {
  results[name] = "pending";
  scenarios[name]!().then(
    (v) => (results[name] = v),
    (e) => (results[name] = `threw ${(e as Error).name}: ${(e as Error).message}`),
  );
  return "started";
};
(globalThis as unknown as { __SK_TEST_FONTS__: unknown }).__SK_TEST_FONTS__ = { events, results, run };

const probe = (id: string, style?: Record<string, string>) =>
  h("div", { class: "row" }, [h("div", { id, class: "probe", style }, TEXT)]);

createApp({
  render: () =>
    h("div", { id: "root" }, [
      probe("pixel"),
      probe("stack"),
      probe("inline", { fontFamily: "'SK Pixel', serif" }),
      showScript.value ? probe("script", { fontFamily: "'SK Script', serif" }) : null,
      probe("plain", { fontFamily: "serif" }),
      showLate.value ? probe("late") : null,
      ...["monospace", "sans-serif", "serif", "system-ui"].map((fontFamily) =>
        h("div", { class: "row" }, [
          ...["iiii", "WWWW"].map((text) => h("div", { class: `probe generic ${text}`, style: { fontFamily } }, text)),
          h("div", { class: "probe generic ja", lang: "ja", style: { fontFamily } }, "WWWWiiii"),
          h("div", { class: "probe generic en", lang: "en", style: { fontFamily } }, "WWWWiiii"),
          ...["Հայերեն", "עברית", "العربية", "ไทย"].flatMap((text) => [
            h("div", { class: "probe generic after-web", style: { fontFamily: `'SK Pixel', ${fontFamily}` } }, text),
            h("div", { class: "probe generic alone", style: { fontFamily } }, text),
          ]),
        ]),
      ),
      h("div", { class: "row", style: { overflow: "hidden" } }, [
        ...(showJoined.value
          ? [
              h("div", { id: "joined", class: "probe", style: { fontFamily: "'Nowhere', 'SK Joined', serif" } }, TEXT),
              h("input", { id: "joined-input", value: TEXT, style: { fontFamily: "'SK Joined', serif" } }),
            ]
          : []),
        ...Array.from({ length: 40 }, (_, i) =>
          h("div", { class: "probe", style: { fontFamily: "serif" } }, `row ${i}`),
        ),
      ]),
      h("div", { class: "unused" }),
    ]),
}).mount();

// Right after mount, which installs the sheet: what the set and `ready` say before any text has
// asked for a face.
results.boot = {
  status: fonts.status,
  size: fonts.size,
  faces: [...fonts].map((f) => `${f.family}:${f.status}`),
};
fonts.ready.then((s) => {
  results.ready = { same: s === fonts, status: s.status, faces: [...s].map((f) => `${f.family}:${f.status}`) };
});
