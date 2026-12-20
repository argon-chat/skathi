import { expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, WINDOWS } from "../src/index";

setDefaultTimeout(60000);
const start = (scale: number) =>
  launch({
    app: "packages/test/fixtures/box-regressions/src/main.ts",
    label: "box-regressions-" + scale,
    window: [640, 640],
    scale,
  });

test("SVG sizing, live viewBox and calc origin", async () => {
  const app = await start(1);
  try {
    const sizes = () =>
      app.eval(
        `["wide","tall","natural","percent","override","attrs"].map(id=>{const b=document.getElementById(id).getBoundingClientRect();return [b.width,b.height]})`,
      );
    expect(await sizes()).toEqual([
      [240, 80],
      [180, 60],
      [240, 80],
      [240, 80],
      [120, 60],
      [100, 50],
    ]);
    await app.eval('document.getElementById("wide").setAttribute("viewBox","0 0 2 1")');
    await Bun.sleep(100);
    expect(await sizes()).toEqual([
      [240, 120],
      [180, 60],
      [240, 80],
      [240, 80],
      [120, 60],
      [100, 50],
    ]);
    expect(
      await app.eval(
        `["blockSvg","stretchSvg"].map(id=>{const b=document.getElementById(id).getBoundingClientRect();return [b.width,b.height]})`,
      ),
    ).toEqual([
      [210, 70],
      [240, 80],
    ]);
    const offsets = (await app.eval(
      `["origin","fixed"].map(id=>{const el=document.getElementById(id),r=el.getBoundingClientRect();return [r.x-el.offsetLeft,r.y-el.offsetTop]})`,
    )) as number[][];
    expect(offsets[0]).toEqual(offsets[1]);
  } finally {
    await app.close();
  }
});

for (const scale of WINDOWS ? [1, 1.5] : [1])
  test("observed boxes and fitted border pixels at " + scale, async () => {
    const app = await start(scale);
    try {
      await app.eval(`globalThis.samples = [[],[],[]];
      ["content-box","border-box","device-pixel-content-box"].forEach((box,i)=>{
        new ResizeObserver(([e])=>{
          const r=e.contentRect,c=e.contentBoxSize[0], b=e.borderBoxSize[0], d=e.devicePixelContentBoxSize[0];
          samples[i].push([r.x,r.y,r.width,r.height,c.inlineSize,c.blockSize,b.inlineSize,b.blockSize,d.inlineSize,d.blockSize]);
        }).observe(document.getElementById("observed"),i?{box}:undefined);
      });0`);
      await Bun.sleep(160);
      await app.eval(
        `new ResizeObserver(([e],o)=>{globalThis.dot=[e.contentRect.width,e.contentRect.height];o.disconnect()}).observe(document.getElementById("wide-dot"));0`,
      );
      await Bun.sleep(120);
      expect(await app.eval("dot")).toEqual([12, 12]);
      await app.eval(`new ResizeObserver(([e],o)=>{const r=e.contentRect;globalThis.svgBox=[r.x,r.y,r.width,r.height];o.disconnect()}).observe(document.getElementById("paddedSvg"));
        document.getElementById("wide-dot").setAttribute("r", "8");
        new ResizeObserver(([e],o)=>{globalThis.newDot=e.contentRect.width;o.disconnect()}).observe(document.getElementById("wide-dot"));0`);
      await Bun.sleep(140);
      expect(await app.eval("svgBox")).toEqual([12, 8, 112, 40]);
      expect(await app.eval("newDot")).toBe(16);
      const first = [16, 8, 166, 52, 166, 52, 200, 70, Math.round(166 * scale), Math.round(52 * scale)];
      expect(await app.eval("samples")).toEqual([[first], [first], [first]]);
      await app.eval('document.getElementById("observed").style.paddingLeft="19px"');
      await Bun.sleep(160);
      const next = [19, 8, 163, 52, 163, 52, 200, 70, Math.round(163 * scale), Math.round(52 * scale)];
      expect(await app.eval("samples")).toEqual([[first, next], [first], [first, next]]);
      if (!SCREENSHOTS) return;
      const shot = readPng(await app.screenshot());
      const k = shot.width / 640;
      for (const id of [
        "square1",
        "square2",
        "square4",
        "round1",
        "round2",
        "round4",
        "top1",
        "top2",
        "top4",
        "outline",
      ]) {
        const b = (await app.query("#" + id)).nodes[0]!.bounds!;
        if (id === "square1" || id === "round2") {
          const inset = id === "square1" ? 0 : Math.floor((8 - 7 / Math.sqrt(2)) * k);
          for (const x of [Math.round(b.x * k) + inset, Math.round((b.x + b.w) * k) - 1 - inset]) {
            for (const y of [Math.round(b.y * k) + inset, Math.round((b.y + b.h) * k) - 1 - inset]) {
              expect(shot.at(x, y)[0], id + " corner " + x + "," + y).toBeLessThan(45);
            }
          }
        }
        const w = id === "outline" ? 2 : Number(id.at(-1));
        const y = Math.floor((b.y + (id === "outline" ? -4 : 0) + w / 2) * k);
        let runs: number[] = [];
        let prev = false;
        for (let x = Math.round((b.x + 16) * k); x < Math.round((b.x + b.w - 16) * k); x++) {
          const black = shot.at(x, y)[0] < 128;
          if (!runs.length || black !== prev) runs.push(0);
          runs[runs.length - 1] = runs.at(-1)! + 1;
          prev = black;
        }
        runs = runs.slice(1, -1);
        expect(runs.length).toBeGreaterThan(10);
        const width = Math.floor(w * k);
        for (const run of runs) expect(Math.abs(run - 3 * width), id + " " + run).toBeLessThanOrEqual(1.6);
      }
      const mids: number[] = [];
      for (const id of ["height", "minimum", "stretch", "leading"]) {
        const b = (await app.query("#" + id)).nodes[0]!.bounds!;
        const rows: number[] = [];
        for (let y = Math.round(b.y * k); y < Math.round((b.y + b.h) * k); y++) {
          for (let x = Math.round((b.x + 10) * k); x < Math.round((b.x + 45) * k); x++) {
            if (shot.at(x, y)[0] < 128) {
              rows.push(y);
              break;
            }
          }
        }
        expect(rows.length).toBeGreaterThan(5);
        mids.push((rows[0]! + rows.at(-1)! + 1) / 2 / k - b.y);
        await app.locator("#" + id).focus();
        await app.eval(`document.getElementById("${id}").select()`);
        await Bun.sleep(80);
        const selection = readPng(await app.screenshot());
        const line: number[] = [];
        for (let y = Math.round(b.y * k); y < Math.round((b.y + b.h) * k); y++) {
          for (let x = Math.round((b.x + 12) * k); x < Math.round((b.x + 35) * k); x++) {
            const [r, g] = selection.at(x, y);
            if (g > 160 && r < 100) {
              line.push(y);
              break;
            }
          }
        }
        expect(line.length).toBeGreaterThan(10);
        expect(Math.abs((line[0]! + line.at(-1)! + 1) / 2 / k - b.y - b.h / 2)).toBeLessThan(1.1);
      }
      for (const mid of mids) expect(Math.abs(mid - 24)).toBeLessThan(3);
    } finally {
      await app.close();
    }
  });

test("focus-visible interpolates the outline colour", async () => {
  const app = await start(1);
  try {
    const color = () => app.eval('getComputedStyle(document.getElementById("height")).outlineColor');
    expect(await color()).toBe("rgb(255, 0, 0)");
    await app.eval(`(() => {
      const field = document.getElementById("height");
      globalThis.outlineColors = [];
      field.addEventListener("focus", () => {
        function sample() {
          const color = getComputedStyle(field).outlineColor;
          outlineColors.push(color);
          if (color !== "rgb(0, 0, 255)") requestAnimationFrame(sample);
        }
        requestAnimationFrame(sample);
      }, { once: true });
    })()`);
    await app.locator("#height").focus();
    const deadline = Date.now() + 5000;
    while ((await color()) !== "rgb(0, 0, 255)" && Date.now() < deadline) await Bun.sleep(50);
    const samples = (await app.eval("outlineColors")) as string[];
    expect(samples.some((c) => c !== "rgb(255, 0, 0)" && c !== "rgb(0, 0, 255)")).toBe(true);
    expect(await color()).toBe("rgb(0, 0, 255)");
    await app.locator("#minimum").focus();
    await app.eval(
      `document.getElementById("minimum").animate([{outlineColor:"blue"},{outlineColor:"blue"}],{duration:5000,fill:"both"});0`,
    );
    await Bun.sleep(100);
    expect(
      await app.eval(
        `(()=>{const s=getComputedStyle(document.getElementById("minimum"));return [s.outlineColor,s.outlineWidth,s.outlineOffset]})()`,
      ),
    ).toEqual(["rgb(0, 0, 255)", "4px", "3px"]);
  } finally {
    await app.close();
  }
});

test("text edits commit on Enter or blur once, script writes stay silent", async () => {
  const app = await start(1);
  try {
    await app.eval(`globalThis.changes=[];globalThis.sequence=[];
      document.getElementById("form").addEventListener("submit",e=>{e.preventDefault();sequence.push("submit")});
      for (const id of ["height","area","minimum"]) for (const name of ["change","blur"])
        document.getElementById(id).addEventListener(name,()=>sequence.push(id+"-"+name));
      document.querySelector("main").addEventListener("change",e=>changes.push([e.target.id,e.target.value]));0`);
    const field = app.locator("#height");
    await field.type("a");
    await field.press("Enter");
    expect(await app.eval("sequence")).toEqual(["height-change", "submit"]);
    await field.press("Enter");
    await app.locator("#area").type("b");
    await app.locator("#area").press("Enter");
    await app.eval('document.getElementById("height").focus()');
    await Bun.sleep(100);
    expect(await app.eval("sequence")).toEqual([
      "height-change",
      "submit",
      "submit",
      "height-blur",
      "area-change",
      "area-blur",
    ]);
    expect(await app.eval("changes")).toEqual([
      ["height", "HHa"],
      ["area", "b\n"],
    ]);
    await app.eval('const el=document.getElementById("height");el.value="script";el.blur()');
    await Bun.sleep(100);
    expect(await app.eval("changes.length")).toBe(2);
    await app.locator("#minimum").type("z");
    await field.focus();
    expect(await app.eval("sequence.slice(-2)")).toEqual(["minimum-change", "minimum-blur"]);
  } finally {
    await app.close();
  }
});

test("number editing exposes only valid numbers and steps at the limits", async () => {
  const app = await start(1);
  try {
    const field = app.locator("#number");
    const number = (prop: string) => app.eval('document.getElementById("number").' + prop);
    await field.type("x-");
    expect(await number("value")).toBe("");
    await field.type("1.x5");
    expect(await number("valueAsNumber")).toBe(-1.5);
    await field.press("ArrowDown");
    await field.press("ArrowDown");
    expect(await number("valueAsNumber")).toBe(-2);
    await number("stepUp(9)");
    expect(await number("valueAsNumber")).toBe(2);
    const b = (await app.query("#number")).nodes[0]!.bounds!;
    const press = async () => {
      const point = { x: b.x + b.w - 20, y: b.y + b.h * 0.75 };
      await app.send("mouse", { kind: "click", ...point });
      await Bun.sleep(100);
    };
    await Bun.sleep(100);
    await press();
    expect(await number("valueAsNumber")).toBe(1.5);
    await app.send("wheel", { selector: "#number", dx: 0, dy: 120 });
    expect(await number("valueAsNumber")).toBe(1.5);
    await number("className='hidden'");
    await Bun.sleep(80);
    await press();
    expect(await number("valueAsNumber")).toBe(1.5);
    await number("className='plain'");
    await Bun.sleep(80);
    await press();
    expect(await number("valueAsNumber")).toBe(1.5);
    await number("stepUp()");
    await number("stepDown()");
    expect(await number("valueAsNumber")).toBe(1.5);
    await field.press("ArrowUp");
    expect(await number("valueAsNumber")).toBe(2);
  } finally {
    await app.close();
  }
});

test("global errors carry the exception and listener dispatch continues", async () => {
  const app = await start(1);
  try {
    await app.eval(`(() => {
      globalThis.failures=[];globalThis.handled=[];globalThis.order=[];
      window.addEventListener("error",e=>{
        failures.push([e.error.kind, e instanceof ErrorEvent, typeof e.filename, typeof e.lineno, typeof e.colno]);
        if(e.error.kind !== "listener") e.preventDefault();
      });
      window.onerror=(message,source,line,column,error)=>{
        handled.push([error.kind,typeof message,typeof source,typeof line,typeof column]);
        return error.kind === "listener";
      };
      const fail=kind=>{throw Object.assign(new Error(),{kind})};
      const node=document.getElementById("height");
      node.addEventListener("click",()=>{order.push(1);fail("listener")});
      node.addEventListener("click",()=>order.push(2));
      node.click();
      setTimeout(()=>fail("timeout"),1);
      const timer=setInterval(()=>{clearInterval(timer);fail("interval")},1);
      requestAnimationFrame(()=>fail("frame"));
      requestIdleCallback(()=>fail("idle"),{timeout:100});
      new MutationObserver((_,o)=>{o.disconnect();fail("mutation")}).observe(node,{attributes:true});
      node.setAttribute("data-probe","1");
      new ResizeObserver((_,o)=>{o.disconnect();fail("resize")}).observe(node);
      new IntersectionObserver((_,o)=>{o.disconnect();fail("intersection")}).observe(node);
      const channel=new MessageChannel();
      channel.port1.onmessage=()=>{channel.port1.close();channel.port2.close();fail("port")};channel.port2.postMessage(0);
      const a=new BroadcastChannel("error-probe"), b=new BroadcastChannel("error-probe");
      b.onmessage=()=>{a.close();b.close();fail("broadcast")};a.postMessage(0);
    })()`);
    const kinds = [
      "broadcast",
      "frame",
      "idle",
      "intersection",
      "interval",
      "listener",
      "mutation",
      "port",
      "resize",
      "timeout",
    ];
    const deadline = Date.now() + 3000;
    while (Number(await app.eval("failures.length")) < kinds.length && Date.now() < deadline) await Bun.sleep(50);
    expect(await app.eval("order")).toEqual([1, 2]);
    expect(await app.eval("failures.sort()")).toEqual(kinds.map((kind) => [kind, true, "string", "number", "number"]));
    expect(await app.eval("handled.sort()")).toEqual(
      kinds.map((kind) => [kind, "string", "string", "number", "number"]),
    );
    await app.expectNoErrors();
    await app.eval(`globalThis.nested=0;
      window.onerror=()=>{nested++;throw new Error()};
      reportError(new Error());0`);
    await Bun.sleep(100);
    expect(await app.eval("nested")).toBe(1);
    expect((await app.logs(0)).entries.filter((e) => e.kind === "error")).toHaveLength(1);
  } finally {
    await app.close();
  }
});

test("a worker reports unhandled exceptions to its owner only after its own error event", async () => {
  const app = await start(1);
  try {
    await app.eval(`(() => {
      const url = URL.createObjectURL(new Blob(['self.onerror = () => { postMessage(1); return false }; setTimeout(()=>{throw new Error()},0)'], {type:"text/javascript"}));
      globalThis.events=[];
      const worker=globalThis.errorWorker=new Worker(url);
      worker.onmessage=e=>events.push(e.data);
      worker.onerror=e=>{events.push(e instanceof ErrorEvent);e.preventDefault();worker.terminate();URL.revokeObjectURL(url)};
    })()`);
    const deadline = Date.now() + 3000;
    while (Number(await app.eval("events.length")) < 2 && Date.now() < deadline) await Bun.sleep(50);
    expect(await app.eval("events")).toEqual([1, true]);
  } finally {
    await app.close();
  }
});

test("computed longhands and shorthands match Chromium, including a pseudo and a forced layout", async () => {
  const app = await start(1);
  try {
    expect(
      await app.eval(
        `(()=>{const e=document.getElementById("contentSizing");return [getComputedStyle(e).boxSizing,getComputedStyle(e,"::before").content,getComputedStyle(e,"::after").content]})()`,
      ),
    ).toEqual(["content-box", String.raw`"a\a b\"c\\d"`, "none"]);
    const keys = [
      "fontFamily",
      "lineHeight",
      "whiteSpace",
      "backgroundColor",
      "borderRadius",
      "margin",
      "padding",
      "border",
      "gap",
      "transition",
      "font",
      "inset",
    ];
    const expected = [
      "Arial, sans-serif",
      "24px",
      "pre-wrap",
      "rgb(14, 165, 233)",
      "8px 4px",
      "2px 6px",
      "1px 2px 3px 4px",
      "2px dashed rgb(18, 52, 86)",
      "5px 10px",
      "opacity 0.25s linear",
      "16px / 24px Arial, sans-serif",
      "auto",
      "rgb(18, 52, 86)",
    ];
    expect(
      await app.eval(`(()=>{const el=document.getElementById("style"),s=getComputedStyle(el);
      return ${JSON.stringify(keys)}.map(k=>s[k]).concat(getComputedStyle(el,"::before").color)})()`),
    ).toEqual(expected);
    expect(
      await app.eval(`(()=>{const el=document.getElementById("style"),s=getComputedStyle(el);
      const names=Array.from(s);
      el.className="changed";
      return [s.width,s.getPropertyValue("white-space"),s.getPropertyValue("--gap"),names.includes("line-height"),names.length===s.length,names.every((v,i)=>s[i]===v&&s.item(i)===v)]})()`),
    ).toEqual(["150px", "pre-wrap", "8px", true, true, true]);
  } finally {
    await app.close();
  }
});

test.skipIf(!WINDOWS)("Armenian glyphs fall through a Latin web face to a listed installed family", async () => {
  const app = await start(1);
  try {
    await app.eval(`document.fonts.load("20px Manrope","Latin").then(()=>globalThis.fontLoaded=true);0`);
    const deadline = Date.now() + 4000;
    while (!(await app.eval("!!globalThis.fontLoaded")) && Date.now() < deadline) await Bun.sleep(50);
    expect(await app.eval(`document.fonts.check("20px Sylfaen") && document.fonts.check("20px Manrope")`)).toBe(true);
    expect(await app.eval(`Array.from(document.fonts).find(f=>f.family==="LateFace")?.status`)).toBe("unloaded");
    const widths = (await app.eval(
      `[0,1,2].map(i=>document.getElementById("font"+i).getBoundingClientRect().width)`,
    )) as number[];
    expect(widths[1]).toBeGreaterThan(30);
    expect(widths[0]).toBe(widths[1]!);
    expect(widths[2]).toBe(widths[1]!);
  } finally {
    await app.close();
  }
});
