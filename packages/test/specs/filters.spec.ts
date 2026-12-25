import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";
import { requires, videoBridge } from "./_capabilities";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/filters/src/main.ts",
  window: [600, 340],
  label: "filters",
});
afterAll(() => app.close());

type Rgb = readonly [number, number, number];
const gray = (v: number): Rgb => [v, v, v];

/** Reads the pixel `dx`, `dy` CSS pixels into the box of `#id`. */
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / 600;
  const boxes = new Map<string, { x: number; y: number }>();
  return async (id: string, dx: number, dy: number): Promise<Rgb> => {
    let box = boxes.get(id);
    if (!box) {
      const read: { x: number; y: number } = await app.eval(
        `(() => { const r = document.getElementById("${id}").getBoundingClientRect(); return { x: r.x, y: r.y }; })()`,
      );
      box = read;
      boxes.set(id, box);
    }
    const [r, g, b] = shot.at(Math.floor((box.x + dx + 0.5) * scale), Math.floor((box.y + dy + 0.5) * scale));
    return [r, g, b];
  };
}

async function shows(at: Awaited<ReturnType<typeof capture>>, id: string, want: Rgb, dx = 30, dy = 30) {
  const got = await at(id, dx, dy);
  const off = Math.max(...got.map((v, i) => Math.abs(v - want[i]!)));
  expect(off, `${id} at ${dx},${dy}: ${got} instead of ${want}`).toBeLessThanOrEqual(3);
}

const computed = (id: string, property: "filter" | "backdropFilter"): Promise<string> =>
  app.eval(`getComputedStyle(document.getElementById("${id}")).${property}`);

test.skipIf(!SCREENSHOTS)("a filter applies its functions in order to all the element paints", async () => {
  let at = await capture();
  // `load` and `decode()` answer from the image's header, before its pixels can be drawn.
  for (const deadline = Date.now() + 10_000; Date.now() < deadline; at = await capture()) {
    if ((await at("image", 30, 30))[0] < 255) break;
    await Bun.sleep(50);
  }
  await shows(at, "bright-gray", gray(54));
  await shows(at, "gray-bright", gray(108));
  await shows(at, "black", gray(0));
  await shows(at, "black", gray(0), 8, 10);
  await shows(at, "translucent", [178, 229, 255]);
  await shows(at, "nested", gray(54));
  // #336699 has a luma of 94.8.
  await shows(at, "image", gray(142));
  await shows(at, "text", gray(54));
});

test.skipIf(!SCREENSHOTS)("a drop shadow keeps its color after the functions before it", async () => {
  const at = await capture();
  for (const [id, box] of [
    ["shadow", gray(95)],
    ["svg-shadow", gray(0)],
  ] as const) {
    await shows(at, id, box, 15, 15);
    await shows(at, id, [255, 0, 0], 45, 45);
    await shows(at, id, gray(255), 45, 15);
  }
});

test.skipIf(!SCREENSHOTS)("the functions before an svg's drop shadow cover its box, not the shadow", async () => {
  const at = await capture();
  // The shape, the background beside it and the border, by their luma.
  await shows(at, "svg-box-shadow", gray(18), 5, 15);
  await shows(at, "svg-box-shadow", gray(95), 20, 15);
  await shows(at, "svg-box-shadow", gray(164), 32, 15);
  await shows(at, "svg-box-shadow", [255, 0, 0], 40, 45);
});

test.skipIf(!SCREENSHOTS)("a color matrix covers the element's filtered backdrop", async () => {
  const at = await capture();
  await shows(at, "url-backdrop", [230, 153, 77]);
  // Half of the picture over the page: red became blue, and the backdrop is the page's.
  await shows(at, "url-both", [26, 51, 204], 15, 30);
  await shows(at, "url-both", [140, 128, 115], 45, 30);
});

test.skipIf(!SCREENSHOTS)("a backdrop function clips each pixel, not their mean", async () => {
  const at = await capture();
  await shows(at, "backdrop-clip", gray(128));
});

test.skipIf(!SCREENSHOTS)("a backdrop filter applies its functions in order", async () => {
  const at = await capture();
  await shows(at, "backdrop-bright-gray", gray(54));
  await shows(at, "backdrop-gray-bright", gray(108));
  await shows(at, "backdrop-blur", [77, 153, 230]);
  // The filter covers the element's backdrop too.
  await shows(at, "both", gray(54), 15, 30);
  await shows(at, "both", gray(186), 45, 30);
});

test.skipIf(!SCREENSHOTS)("a filtered child keeps the edge of the rounded corner that cuts it", async () => {
  const at = await capture();
  let edge = 0;
  for (let i = 0; i < 12; i++) {
    const plain = await at("round", i, 11 - i);
    if (plain[0] > 20 && plain[0] < 235) edge++;
    await shows(at, "round-filtered", plain, i, 11 - i);
  }
  expect(edge).toBeGreaterThan(0);
});

test.skipIf(!SCREENSHOTS)("Tailwind's utilities draw", async () => {
  const at = await capture();
  await shows(at, "tw-both", gray(47));
  await shows(at, "tw-backdrop", gray(47));
});

test("transitions, keyframes and scripts animate between lists", async () => {
  const state: Record<string, string> = await app.eval(`(() => {
    const filter = (id) => getComputedStyle(document.getElementById(id));
    const before = filter("fade").filter;
    document.getElementById("fade").classList.add("on");
    const animation = document.getElementById("script").animate(
      [{ filter: "brightness(3)" }, { filter: "brightness(1) grayscale(1)" }],
      { duration: 1000, fill: "both" },
    );
    animation.pause();
    animation.currentTime = 500;
    return { before };
  })()`);
  expect(state.before).toBe("none");
  const list = await computed("fade", "filter");
  const [, bright, gone] = /^brightness\(([\d.]+)\) grayscale\(([\d.]+)\)$/.exec(list) ?? [];
  expect(Number(bright), list).toBeCloseTo(0.75, 1);
  expect(Number(gone), list).toBeCloseTo(0.5, 1);
  expect(await computed("script", "filter")).toBe("brightness(2) grayscale(0.5)");
  expect(await computed("dim", "backdropFilter")).toBe("brightness(0.5) grayscale(0.5)");
  if (!SCREENSHOTS) return;
  const at = await capture();
  await shows(at, "script", [144, 195, 221]);
  await shows(at, "keyframes", [36, 49, 62]);
});

test("CSS.supports() and the computed style agree with what is drawn", async () => {
  expect(await computed("bright-gray", "filter")).toBe("brightness(2) grayscale(1)");
  expect(await computed("tw-both", "filter")).toBe("brightness(0.5) grayscale(1)");
  const supported: Record<string, boolean> = await app.eval(`(() => {
    const values = ["grayscale(1) brightness(150%)", "sepia(1)", "brightness(2) sepia(1)"];
    return Object.fromEntries(["filter", "backdrop-filter"].flatMap((property) =>
      values.map((value) => [property + ": " + value, CSS.supports(property, value)])));
  })()`);
  for (const [declaration, supports] of Object.entries(supported)) {
    expect(supports, declaration).toBe(!declaration.includes("sepia"));
  }
});

requires(await videoBridge(), test.skipIf(!SCREENSHOTS))("a filter covers a video's frames", async () => {
  const deadline = Date.now() + 15_000;
  for (;;) {
    const at = await capture();
    const [plain, filtered] = [await at("video", 30, 30), await at("gray-video", 30, 30)];
    const spread = (c: Rgb) => Math.max(...c) - Math.min(...c);
    if (spread(plain) > 20) {
      const luma = plain[0] * 0.2126 + plain[1] * 0.7152 + plain[2] * 0.0722;
      expect(Math.abs(filtered[0] - luma), `${plain} became ${filtered}`).toBeLessThanOrEqual(6);
      expect(spread(filtered)).toBeLessThanOrEqual(2);
      return;
    }
    if (Date.now() > deadline) throw new Error(`the clip shows no color to filter: ${plain}`);
    await Bun.sleep(200);
  }
});
