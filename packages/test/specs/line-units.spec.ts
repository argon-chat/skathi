import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/em/src/main.ts",
  window: [520, 360],
  label: "line-units",
});
afterAll(() => app.close());

const read = async (id: string) =>
  JSON.parse(
    await app.eval(`JSON.stringify((() => {
    const el = document.getElementById(${JSON.stringify(id)});
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return [box.width, box.height, style.fontSize, style.lineHeight, style.marginLeft];
  })())`),
  ) as [number, number, string, string, string];

test("line units follow inherited numbers, absolute leading and the root through a restyle", async () => {
  await app.eval(`(() => {
    document.documentElement.style.lineHeight = "23px";
    const add = (parent, id, css) => {
      const el = document.createElement("div");
      el.id = id;
      el.style.cssText = "flex-shrink:0;" + css;
      parent.appendChild(el);
      return el;
    };
    const parent = add(document.body, "lines", "position:absolute;top:0;left:200px;display:flex;flex-direction:column;align-items:flex-start;font-size:10px;line-height:2");
    add(parent, "numeric", "font-size:15px;height:calc(2lh + 4px);width:3rlh;margin-left:1lh;max-height:4lh");
    add(parent, "relative", "font-size:0.5lh;line-height:calc(1lh + 2px);width:1rlh;height:1lh");
  })()`);
  expect(await app.eval('getComputedStyle(document.getElementById("numeric")).maxHeight')).toBe("120px");
  expect(await read("numeric")).toEqual([69, 64, "15px", "30px", "30px"]);
  expect(await read("relative")).toEqual([23, 22, "10px", "22px", "0px"]);
  await app.eval('document.getElementById("lines").style.lineHeight = "18px"');
  expect(await read("numeric")).toEqual([69, 40, "15px", "18px", "18px"]);
  expect(await read("relative")).toEqual([23, 20, "9px", "20px", "0px"]);
  await app.eval('document.documentElement.style.lineHeight = "32px"');
  expect(await read("numeric")).toEqual([96, 40, "15px", "18px", "18px"]);
}, 30000);

test("container conditions track both the container and root line heights", async () => {
  await app.eval(`(() => {
    document.documentElement.style.lineHeight = "30px";
    const panel = document.createElement("div");
    panel.id = "panel";
    panel.style.cssText = "position:absolute;left:300px;top:0;width:60px;height:60px;container-type:inline-size;line-height:30px";
    const item = document.createElement("div");
    item.id = "item";
    panel.appendChild(item);
    document.body.appendChild(panel);
    const sheet = document.createElement("style");
    sheet.textContent = "#item { width:10px;height:5px;line-height:100px } @container (width >= calc(1lh + 1rlh)) { #item {width:40px} }";
    document.head.appendChild(sheet);
  })()`);
  expect((await read("item"))[0]).toBe(40);
  await app.eval('document.getElementById("panel").style.lineHeight = "40px"');
  expect((await read("item"))[0]).toBe(10);
  await app.eval('document.documentElement.style.lineHeight = "20px"');
  expect((await read("item"))[0]).toBe(40);
}, 30000);

test("animation endpoints use the target and root line heights", async () => {
  await app.eval(`(() => {
    document.documentElement.style.lineHeight = "30px";
    document.getElementById("rem").style.lineHeight = "20px";
  })()`);
  await app.eval(`(() => {
    const animation = document.getElementById("rem").animate({ width: ["1lh", "calc(2rlh + 4px)"] }, 1000);
    animation.pause();
    animation.currentTime = 500;
  })()`);
  expect((await read("rem"))[0]).toBe(42);
}, 30000);

test("one normal line matches the laid out text at both font sizes", async () => {
  await app.eval(`(() => {
    const parent = document.getElementById("lh-num").parentElement;
    parent.style.lineHeight = "normal";
    const bar = document.createElement("div");
    bar.id = "normal-line";
    bar.style.cssText = "height:1lh;width:20px";
    parent.appendChild(bar);
  })()`);
  let previous = 0;
  for (const size of [14, 30]) {
    await app.eval(`["lh-num", "normal-line"].forEach(id => document.getElementById(id).style.fontSize = "${size}px")`);
    const [, text] = await read("lh-num");
    const [, bar] = await read("normal-line");
    expect(Math.abs(text - bar)).toBeLessThanOrEqual(1);
    expect(bar).toBeGreaterThan(previous);
    previous = bar;
  }
}, 30000);
