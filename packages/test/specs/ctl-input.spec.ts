import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/query-state/src/main.ts",
  window: [460, 340],
  label: "ctl-input",
});
afterAll(() => app.close());

const focus = async () =>
  app.eval(
    `Array.from(document.querySelectorAll(":focus"), el => el.id + (el.matches(":focus-visible") ? "+" : "")).join(",")`,
  );

test("click uses pointer focus, while focus and key use keyboard focus", async () => {
  await app.send("focus", { selector: "#a" });
  expect(await focus()).toBe("a+");
  await app.send("click", { selector: "#b" });
  expect(await focus()).toBe("b");
  await app.send("key", { key: "ArrowRight" });
  expect(await focus()).toBe("b+");
  await app.send("click", { selector: "#field" });
  expect(await focus()).toBe("field+");
  await app.send("focus", { selector: "#b" });
  expect(await focus()).toBe("b+");
  await app.send("click", { selector: "#b" });
  expect(await focus()).toBe("b");
}, 30000);

test("a press focuses the nearest focusable ancestor or clears focus", async () => {
  await app.send("focus", { selector: "#field" });
  await app.send("click", { selector: "#pad" });
  expect(await focus()).toBe("");
  await app.eval(`(() => {
    const label = document.createElement("span");
    label.id = "label";
    label.textContent = "label";
    label.style.cssText = "display:block;width:40px;height:20px";
    document.getElementById("b").appendChild(label);
  })()`);
  await app.send("click", { selector: "#label" });
  expect(await focus()).toBe("b");
  await expect(app.send("focus", { selector: "#pad" })).rejects.toThrow();
  expect(await focus()).toBe("b");
  await app.eval('document.getElementById("pad").addEventListener("mousedown", event => event.preventDefault())');
  await app.send("click", { selector: "#pad" });
  expect(await focus()).toBe("b");
}, 30000);

test("selector gestures reveal the nearest edges in both scrollers, coordinates leave them alone", async () => {
  await app.eval(`(() => {
    const add = (parent, id, css) => {
      const el = document.createElement('div');
      el.id = id;
      el.style.cssText = "flex-shrink:0;display:flex;flex-direction:column;" + css;
      parent.appendChild(el);
      return el;
    };
    const outer = add(document.body, "outer", "position:absolute;top:10px;left:260px;width:160px;height:120px;overflow:scroll");
    add(outer, "gap1", "height:400px");
    const inner = add(outer, "inner", "width:140px;height:80px;overflow:scroll");
    add(inner, "gap2", "height:700px");
    const row = add(inner, "target", "height:30px;width:100px;background:red");
    add(inner, "tail2", "height:200px");
    add(outer, "tail1", "height:200px");
    row.addEventListener("click", () => globalThis.rowClicks++);
    globalThis.rowClicks = 0;
  })()`);
  const offsets = () => app.eval(`["outer","inner"].map(id => document.getElementById(id).scrollTop).join(",")`);
  const reset = () => app.eval(`["outer","inner"].forEach(id => document.getElementById(id).scrollTop = 0)`);
  await app.send("mouse", { x: 290, y: 30, kind: "move" });
  expect(await offsets()).toBe("0,0");
  await app.send("mouse", { selector: "#target", kind: "move" });
  expect(await offsets()).toBe("360,650");
  await app.send("mouse", { selector: "#target", kind: "move" });
  expect(await offsets()).toBe("360,650");
  expect(await app.eval('String(document.getElementById("target").matches(":hover"))')).toBe("true");
  await reset();
  await app.send("mouse", { selector: "#target", kind: "click" });
  expect(await offsets()).toBe("360,650");
  expect(await app.eval("String(rowClicks)")).toBe("1");
  await reset();
  await app.send("click", { selector: "#target" });
  expect(await offsets()).toBe("360,650");
  expect(await app.eval("String(rowClicks)")).toBe("2");
  await app.eval('document.getElementById("target").style.height = "400px"');
  await app.send("mouse", { selector: "#target", kind: "click" });
  expect(await app.eval("String(rowClicks)")).toBe("3");
}, 30000);

test("a fixed box and its children leave the enclosing scroller alone", async () => {
  await app.eval(`(() => {
    const scroller = document.createElement("div");
    scroller.id = "fixed-parent";
    scroller.style.cssText = "position:absolute;left:260px;top:150px;width:150px;height:60px;overflow:scroll";
    const filler = document.createElement("div");
    filler.style.cssText = "height:600px;flex-shrink:0";
    scroller.appendChild(filler);
    const fixed = document.createElement("div");
    fixed.id = "fixed";
    fixed.style.cssText = "position:fixed;top:150px;left:10px;width:120px;height:40px;background:blue";
    const child = document.createElement("div");
    child.id = "fixed-child";
    child.style.cssText = "width:40px;height:30px;background:red";
    fixed.appendChild(child);
    scroller.appendChild(fixed);
    document.body.appendChild(scroller);
  })()`);
  await app.eval('document.getElementById("fixed-parent").scrollTop = 90');
  for (const selector of ["#fixed", "#fixed-child"]) {
    await app.send("mouse", { selector, kind: "move" });
    expect(await app.eval('document.getElementById("fixed-parent").scrollTop')).toBe(90);
  }
}, 30000);

test("hidden, empty and covered boxes reject selector gestures", async () => {
  await app.eval(`(() => {
    const pad = document.getElementById("pad");
    const cover = document.createElement("div");
    cover.style.cssText = "position:absolute;inset:0;background:black;z-index:10";
    pad.style.position = "relative";
    pad.appendChild(cover);
    document.getElementById("a").style.display = "none";
    document.getElementById("field").style.visibility = "hidden";
    document.getElementById("b").style.cssText = "width:0;height:0;padding:0;border:0";
  })()`);
  for (const selector of ["#a", "#field", "#b", "#pad-inner"]) {
    for (const cmd of ["mouse", "click"]) {
      await expect(app.send(cmd, { selector })).rejects.toThrow();
    }
  }
}, 30000);
