import { expect, test } from "bun:test";
import {
  assign,
  controlsFor,
  changeStops,
  cssText,
  draftFrom,
  parseShading,
  readEffects,
  type EffectInfo,
} from "../src/effects-model";

const param = (name: string, kind: string, slot: number, required: boolean, def: number[], range: number[] | null) => ({
  name,
  kind,
  slot,
  required,
  default: def,
  range,
});

const manifest = {
  schema: 99,
  kind: "builtin",
  effects: [
    {
      name: "noise",
      doc: "film grain",
      backdrop: false,
      signature: "noise(<number:amount>, <length:scale>?, <number:speed>?)",
      bleedParam: null,
      animatedParam: 2,
      params: [
        param("amount", "number", 0, true, [0.25, 0, 0, 0], [0, 1]),
        param("scale", "length", 1, false, [1.5, 0, 0, 0], [0.05, 64]),
        param("speed", "number", 2, false, [0, 0, 0, 0], [0, 120]),
      ],
    },
    {
      name: "glow",
      backdrop: false,
      signature: "glow(<color>?, <length:radius>, <number:strength>)",
      bleedParam: 0,
      animatedParam: null,
      params: [
        param("color", "color", 4, false, [1, 1, 1, 1], null),
        param("radius", "length", 0, true, [16, 0, 0, 0], [0, 256]),
        param("strength", "number", 1, true, [0.75, 0, 0, 0], [0, 1]),
      ],
    },
  ],
};

const app = {
  schema: 99,
  kind: "user",
  effects: [
    {
      name: "lens",
      backdrop: true,
      backdropRadiusParam: 3,
      content: true,
      history: true,
      signature: "lens(<number:center.x>, <number:center.y>, <length:size>?)",
      futureMarker: true,
      params: [
        param("center.x", "number", 0, true, [0.5, 0, 0, 0], null),
        param("center.y", "number", 1, true, [0.5, 0, 0, 0], null),
        param("size", "length", 2, false, [40, 0, 0, 0], null),
        { ...param("pointer", "pointer", 12, false, [0, 0], null), host: "pointer" },
      ],
    },
    {
      name: "grade",
      backdrop: true,
      signature: "grade(<texture:lut>, <number:amount>?, <texture:normals>?)",
      params: [
        { ...param("lut", "texture", 0, true, [0, 0, 0, 0], null), texture: 0, linear: true },
        param("amount", "number", 2, false, [1, 0, 0, 0], [0, 1]),
        { ...param("normals", "texture", 4, false, [0, 0, 0, 0], null), texture: 1, linear: false },
      ],
    },
  ],
};

function effects(): EffectInfo[] {
  return readEffects(
    [
      { origin: "builtin", builtin: true, manifest },
      { origin: "the app's payload", builtin: false, manifest: app },
    ],
    [
      { name: "noise", id: 0, builtin: true },
      { name: "glow", id: 1, builtin: true },
      { name: "lens", id: 2, builtin: false },
      { name: "grade", id: 3, builtin: false },
    ],
  );
}

const named = (name: string): EffectInfo => effects().find((e) => e.name === name)!;

test("enum controls preserve declaration order and write CSS names for numeric and resolved slots", () => {
  const names = ["Corners", "Red", "SoftDots", "Grid", "Rings", "Waves", "Stripes"];
  const cases = names.map((name, i) => ({
    name,
    css: name === "SoftDots" ? "soft-dots" : name.toLowerCase(),
    value: 7 - i * 2,
  }));
  const shape = { ...param("shape", "enum", 1, false, [7, 0, 0, 0], null), cases };
  const manifest = { effects: [{ name: "pattern", params: [shape] }] };
  const effect = readEffects([{ origin: "app", builtin: false, manifest }], [])[0]!;
  const control = controlsFor(effect)[0]!;
  expect(control.type === "enum" && control.param.cases.map((c) => c.name)).toEqual(names);
  for (const arg of ["3", "SoftDots", "SOFT-DOTS"]) {
    const draft = draftFrom(effect, `pattern(${arg})`, null);
    expect(draft.values.shape).toEqual([3]);
    expect(cssText(effect, draft)).toBe("pattern(soft-dots)");
  }
  const draft = draftFrom(effect, "pattern(7)", [0, -3]);
  expect(cssText(effect, draft)).toBe("pattern(waves)");
  expect(cssText(effect, draftFrom(effect, "pattern(var(--shape))", [0, 3]))).toBe("pattern(soft-dots)");
  draft.values.shape = [5];
  expect(cssText(effect, draft)).toBe("pattern(red)");
  const omitted = draftFrom(effect, "pattern()", null);
  expect(omitted.values.shape).toEqual([7]);
  expect(cssText(effect, omitted)).toBe("pattern()");
  const amount = named("noise").params[0]!;
  const tiles = { ...effect, params: [...effect.params, amount] };
  expect([...assign(tiles, ["3"])]).toEqual([["amount", "3"]]);
});

test("a resolved tint skips the optional enum when applying a variable argument", () => {
  const params = [
    param("amount", "number", 0, true, [1], null),
    {
      ...param("shape", "enum", 1, false, [0], null),
      cases: [{ name: "Corners", css: "corners", value: 0 }],
    },
    param("tint", "color", 4, false, [1, 1, 1, 1], null),
  ];
  const manifest = { effects: [{ name: "pattern", params }] };
  const effect = readEffects([{ origin: "app", builtin: false, manifest }], [])[0]!;
  const draft = draftFrom(effect, "pattern(1, var(--tint))", [1, 0, 0, 0, 0, 0, 1, 1]);
  expect(draft.enabled).toEqual({ amount: true, shape: false, tint: true });
  expect(cssText(effect, draft)).toBe("pattern(1, #0000ff)");
});

test("a variable for the entire effect preserves optional scalar and color values on Apply", () => {
  const params = [
    param("amount", "number", 0, true, [1], null),
    param("radius", "length", 1, false, [8], null),
    param("tint", "color", 4, false, [1, 1, 1, 1], null),
  ];
  const manifest = { effects: [{ name: "frost", params }] };
  const effect = readEffects([{ origin: "app", builtin: false, manifest }], [])[0]!;
  const draft = draftFrom(effect, "var(--panel)", [0.4, 16, 0, 0, 1, 0, 0, 1]);
  expect(cssText(effect, draft)).toBe("frost(0.4, 16px, #ff0000)");
});

test("press inputs appear as host flags without CSS controls", () => {
  const manifest = { effects: [{ name: "tap", pressParam: 0, releaseParam: 4, params: [] }] };
  const effect = readEffects([{ origin: "app", builtin: false, manifest }], [])[0]!;
  expect(effect.flags.map((f) => f.label)).toEqual(["SkPress", "SkRelease"]);
  expect(controlsFor(effect)).toEqual([]);
});

test("a manifest with fields and kinds this panel does not know still reads", () => {
  const lens = named("lens");
  expect(lens.loaded).toBe(true);
  expect(lens.params.map((p) => [p.name, p.editable])).toEqual([
    ["center.x", true],
    ["center.y", true],
    ["size", true],
    ["pointer", false],
  ]);
  expect(lens.flags.map((f) => f.key)).toEqual(["backdrop", "content", "history", "futureMarker"]);
  expect(named("noise").flags.map((f) => f.key)).toEqual(["animated"]);
  expect(named("glow").flags.map((f) => f.key)).toEqual(["bleed"]);
});

test("vector components share a control and a host-filled parameter gets no editor", () => {
  const controls = controlsFor(named("lens"));
  expect(controls.map((c) => c.type)).toEqual(["vector", "scalar", "fixed"]);
  const vector = controls[0]!;
  expect(vector.type === "vector" && vector.parts.map((p) => p.axis)).toEqual(["x", "y"]);
  const size = controls[1]!;
  expect(size.type === "scalar" && size.scalar.unit).toBe("px");
  expect(size.type === "scalar" && size.scalar.max).toBeGreaterThanOrEqual(40);
});

test("arguments land on parameters the way the host matches them", () => {
  const glow = named("glow");
  expect([...assign(glow, parseShading("glow(12px, 0.8)")!.args)]).toEqual([
    ["radius", "12px"],
    ["strength", "0.8"],
  ]);
  expect([...assign(glow, parseShading("glow(rgb(255, 0, 0), 12px, 0.8)")!.args).keys()]).toEqual([
    "color",
    "radius",
    "strength",
  ]);
});

test("a draft is read from the declaration and written back unchanged", () => {
  const glow = named("glow");
  const draft = draftFrom(glow, "glow(#ff000080, 12px, 0.8)", null);
  expect(draft.enabled).toEqual({ color: true, radius: true, strength: true });
  expect(cssText(glow, draft)).toBe("glow(#ff000080, 12px, 0.8)");

  const resolved = [20, 0.5, 0, 0, 1, 1, 1, 1];
  const fromHost = draftFrom(glow, "glow(20px, 0.5)", resolved);
  expect(fromHost.enabled.color).toBe(false);
  expect(cssText(glow, fromHost)).toBe("glow(20px, 0.5)");
});

test("a texture parameter is edited as the address inside url()", () => {
  const grade = named("grade");
  expect(controlsFor(grade).map((c) => c.type)).toEqual(["texture", "scalar", "texture"]);

  const draft = draftFrom(grade, `grade(url("assets/lut a.png"), url(n.png))`, [256, 16, 1, 0, 64, 64]);
  expect(draft.urls).toEqual({ lut: "assets/lut a.png", normals: "n.png" });
  expect(draft.enabled).toEqual({ lut: true, amount: false, normals: true });
  expect(cssText(grade, draft)).toBe(`grade(url("assets/lut a.png"), url(n.png))`);

  draft.urls.normals = "";
  expect(cssText(grade, draft)).toBe(`grade(url("assets/lut a.png"))`);
});

test("a switched-off optional length is still written when a following 0 would land on it", () => {
  const noise = named("noise");
  const draft = draftFrom(noise, "noise(0.3)", null);
  draft.enabled.speed = true;
  draft.values.speed = [0];
  const text = cssText(noise, draft);
  expect(text).toBe("noise(0.3, 1.5px, 0)");
  expect(assign(noise, parseShading(text)!.args).get("speed")).toBe("0");
});

test("a list skips an optional single colour without splitting functional colours", () => {
  const params = [
    param("tint", "color", 0, false, [1, 1, 1, 1], null),
    { ...param("palette", "colors", 4, false, [1], null), capacity: 3, stops: [[1, 0, 0, 1]] },
  ];
  const [effect] = readEffects(
    [{ origin: "app", builtin: false, manifest: { effects: [{ name: "grain", params }] } }],
    [],
  );
  const single = "rgb(0 0 255 / 50%)";
  expect(assign(effect!, [single]).get("tint")).toBe(single);
  const pair = `var(--accent) ${single}`;
  expect(assign(effect!, [pair]).get("palette")).toBe(pair);
  expect(cssText(effect!, draftFrom(effect!, "grain(#fff #000)", null))).toBe("grain(#ffffff #000000)");
});

test("edit resolved palette stops, preserve alpha and enforce both count limits", () => {
  const params = [
    param("amount", "number", 0, true, [1], null),
    { ...param("palette", "colors", 1, false, [1], null), capacity: 3, stops: [[1, 0, 0, 1]] },
    param("size", "length", 2, true, [2], null),
  ];
  const [effect] = readEffects(
    [{ origin: "app", builtin: false, manifest: { effects: [{ name: "grain", params }] } }],
    [],
  );
  const palette = effect!.params[1]!;
  expect(controlsFor(effect!)[1]?.type).toBe("colors");
  const draft = draftFrom(
    effect!,
    "grain(0.4, var(--pair), 12px)",
    [0.4, 2, 12],
    [
      {
        slot: 1,
        stops: [
          [1, 0, 0, 0.5],
          [0, 1, 0, 1],
        ],
      },
    ],
  );
  expect(cssText(effect!, draft)).toBe("grain(0.4, #ff000080 #00ff00, 12px)");
  expect(changeStops(draft, palette)).toBe(true);
  draft.palettes.palette![2] = [0, 0, 1, 1];
  expect(changeStops(draft, palette)).toBe(false);
  expect(cssText(effect!, draft)).toBe("grain(0.4, #ff000080 #00ff00 #0000ff, 12px)");
  expect(changeStops(draft, palette, 1)).toBe(true);
  expect(changeStops(draft, palette, 0)).toBe(true);
  expect(changeStops(draft, palette, 0)).toBe(false);
  expect(cssText(effect!, draft)).toBe("grain(0.4, #0000ff, 12px)");
  const omitted = draftFrom(effect!, "grain(1, 2px)", null);
  expect(cssText(effect!, omitted)).toBe("grain(1, 2px)");
  omitted.enabled.palette = true;
  expect(cssText(effect!, omitted)).toBe("grain(1, #ff0000, 2px)");
  expect(cssText(effect!, draftFrom(effect!, "grain(1, #fff #000, 2px)", null))).toBe("grain(1, #ffffff #000000, 2px)");
});
