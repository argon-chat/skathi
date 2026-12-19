import { afterAll, expect, test } from "bun:test";
import { launch, expect as ui, type SkApp } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/date-input/src/main.ts",
  window: [520, 520],
  label: "date-input",
});
afterAll(() => app.close());
const T = 30000;
async function keys(target: SkApp, ...list: string[]) {
  for (const k of list) await target.press(k);
}
const value = (id: string) => app.eval(`document.getElementById("${id}").value`);
const clear = () => app.eval("events.length=0");
const log = async () => JSON.parse(String(await app.eval("JSON.stringify(events)"))) as string[];
async function popup(open: boolean) {
  const end = Date.now() + 3000;
  do {
    const windows = (await app.send("windows")).windows as {
      kind: string;
      id: number;
      margin: number;
      viewport: { w: number; h: number };
    }[];
    const p = windows.find((w) => w.kind === "popup");
    if (!!p === open) return p;
    await Bun.sleep(40);
  } while (Date.now() < end);
  throw new Error("Picker did not reach expected state");
}
test(
  "US and British segments, v-model, clear and blur commit",
  async () => {
    await app.locator("#us").focus();
    await keys(app, ..."1231");
    expect(await value("us")).toBe("");
    expect(await log()).toEqual([]);
    await keys(app, ..."2026");
    expect(await log()).toEqual(["input=2026-12-31"]);
    await ui(app.locator("#echo")).toHaveText("2026-12-31");
    await keys(app, "ArrowLeft", "ArrowUp");
    expect(await value("us")).toBe("2027-01-01");
    await app.locator("#gb").focus();
    expect((await log()).slice(-2)).toEqual(["input=2027-01-01", "change=2027-01-01"]);
    await keys(app, ..."31/12/2026");
    expect(await value("gb")).toBe("2026-12-31");
    await keys(app, "Backspace");
    expect(await value("gb")).toBe("");
    expect(await app.eval("document.getElementById('gb').validity.badInput")).toBe(true);
  },
  T,
);

test(
  "script values, UTC conversions, ISO weeks, steps and validation",
  async () => {
    await app.locator("#bounded").focus();
    await keys(app, "Backspace");
    expect(await value("bounded")).toBe("");
    expect(await app.eval("document.getElementById('bounded').validity.badInput")).toBe(true);
    await clear();
    expect(
      await app.eval(`(() => {
      const field=document.getElementById("bounded");
      field.value="";
      return !field.validity.badInput && document.getElementById("form").checkValidity();
    })()`),
    ).toBe(true);
    await app.locator("#gb").focus();
    const result = await app.eval(`(()=>{
 const [d,w,m,t,l]=["bounded","week","month","time","local"].map(id=>document.getElementById(id));
 d.value="2026-02-29";
 const invalid=d.value;
 d.valueAsDate=new Date(Date.UTC(2026,11,15,12));d.stepUp(3);
 w.valueAsDate=new Date(Date.UTC(2021,0,1));
 m.valueAsNumber=-1;
 t.value="12:01"; const mismatch=t.validity.stepMismatch;t.stepUp();
 l.value="2026-12-15 12:00:00.000";
 const r=[invalid,d.value,d.valueAsNumber,d.valueAsDate.toISOString(),w.value,w.valueAsDate.toISOString(),m.value,m.valueAsNumber,mismatch,t.value,l.value,l.valueAsDate];
 d.value="2026-12-20";r.push(d.validity.rangeOverflow);document.getElementById("form").reset();r.push(d.value);
 t.value="14:30:00";r.push(t.value);
 t.valueAsNumber=86400000;r.push(t.value);
 t.valueAsNumber=-1;r.push(t.value);
 d.value="02026-12-15";r.push(d.value);
 document.getElementById("form").reset();
 return JSON.stringify(r);
 })()`);
    expect(JSON.parse(String(result))).toEqual([
      "",
      "2026-12-16",
      Date.UTC(2026, 11, 16),
      "2026-12-16T00:00:00.000Z",
      "2020-W53",
      "2020-12-28T00:00:00.000Z",
      "1969-12",
      -1,
      true,
      "12:15",
      "2026-12-15T12:00",
      null,
      true,
      "2026-12-15",
      "14:30:00",
      "00:00",
      "23:59:59.999",
      "02026-12-15",
    ]);
    expect(await log()).toEqual([]);
  },
  T,
);

test(
  "showPicker, bounds, keyboard choice and one commit",
  async () => {
    await clear();
    await app.send("mouse", { selector: "#pick", kind: "click" });
    await popup(true);
    await keys(app, "ArrowRight", "ArrowRight", "Enter");
    expect(await value("bounded")).toBe("2026-12-15");
    await keys(app, "ArrowLeft", "Enter");
    await popup(false);
    expect(await log()).toEqual(["showpicker=2026-12-15", "input=2026-12-16", "change=2026-12-16"]);
  },
  T,
);

test(
  "Alt+Down, Escape, indicator, outside press and canceled showpicker",
  async () => {
    await app.locator("#bounded").focus();
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "Escape");
    await popup(false);
    const b = (await app.query("#bounded")).nodes[0]!.bounds!;
    await app.send("mouse", { x: b.x + b.w - 10, y: b.y + b.h / 2, kind: "click" });
    await popup(true);
    await app.send("mouse", { x: 490, y: 430, kind: "click" });
    await popup(false);
    await clear();
    await app.locator("#custom").focus();
    await keys(app, "Alt+ArrowDown");
    expect(await log()).toEqual(["showpicker="]);
    await popup(false);
    await app.expectNoErrors();
  },
  T,
);

test(
  "calendar pointer selects an enabled day and ignores a disabled day",
  async () => {
    await app.locator("#bounded").focus();
    await keys(app, "Alt+ArrowDown");
    const panel = await popup(true);
    if (!panel) throw new Error("Missing calendar");
    const { id: window, margin, viewport } = panel;
    // Two header rows and six weeks. December 13 and 14 occupy the first two cells of week three.
    const click = (col: number) =>
      app.send("mouse", {
        window,
        x: margin + ((viewport.w - 2 * margin) * (col + 0.5)) / 7,
        y: margin + ((viewport.h - 2 * margin) * (2 + 2.5)) / 8,
        kind: "click",
      });
    await click(0);
    expect((await popup(true))?.id).toBe(window);
    await click(1);
    await popup(false);
    expect(await value("bounded")).toBe("2026-12-14");
  },
  T,
);

test(
  "a US week picker selects a Monday-based ISO week by its row number",
  async () => {
    await app.eval("document.getElementById('week').value='2020-W53'");
    await app.locator("#week").focus();
    await keys(app, "Alt+ArrowDown");
    const panel = await popup(true);
    if (!panel) throw new Error("Missing week calendar");
    const { id: window, margin, viewport } = panel;
    // December 2020 begins on Tuesday. Its second calendar row starts Monday December 7.
    await app.send("mouse", {
      window,
      kind: "click",
      x: margin + ((viewport.w - 2 * margin) * 0.5) / 8,
      y: margin + ((viewport.h - 2 * margin) * (2 + 1.5)) / 8,
    });
    await popup(false);
    expect(await value("week")).toBe("2020-W50");
  },
  T,
);

test(
  "Shift+Tab enters at the year, and Home and End follow the local week",
  async () => {
    await app.eval("document.getElementById('gb').value='2026-12-15'");
    await app.locator("#bounded").focus();
    await keys(app, "Shift+Tab", "ArrowUp");
    expect(await value("gb")).toBe("2027-12-15");
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "Home", "Enter");
    await popup(false);
    expect(await value("gb")).toBe("2027-12-13");
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "End", "Enter");
    await popup(false);
    expect(await value("gb")).toBe("2027-12-19");
  },
  T,
);

test(
  "Alt+Up dismisses, Alt+Down and out-of-range page moves keep the cursor",
  async () => {
    await app.eval("document.getElementById('bounded').value='2026-12-15'");
    await app.locator("#bounded").focus();
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "ArrowRight", "Alt+ArrowUp");
    await popup(false);
    expect(await value("bounded")).toBe("2026-12-15");
    for (const key of ["PageDown", "PageUp", "Alt+ArrowDown"]) {
      await keys(app, "Alt+ArrowDown");
      await popup(true);
      await keys(app, key, "Enter");
      await popup(false);
      expect(await value("bounded")).toBe("2026-12-15");
    }
  },
  T,
);

test(
  "US time segments and picker convert the day period to a 24-hour value",
  async () => {
    await app.locator("#clock").focus();
    await keys(app, ..."1230");
    expect(await value("clock")).toBe("");
    await keys(app, "a");
    expect(await value("clock")).toBe("00:30");
    await keys(app, "p");
    expect(await value("clock")).toBe("12:30");
    await keys(app, "ArrowDown");
    expect(await value("clock")).toBe("00:30");
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "ArrowDown", "ArrowRight", "ArrowRight", "ArrowDown", "Enter");
    await popup(false);
    expect(await value("clock")).toBe("13:30");
    await app.locator("#quebec").focus();
    await keys(app, ..."1h45");
    expect(await value("quebec")).toBe("01:45");
  },
  T,
);

test(
  "time columns and segmented Tab",
  async () => {
    await app.eval("document.getElementById('time').value = ''");
    await app.locator("#time").focus();
    await keys(app, ..."1430", "Shift+Tab", "ArrowUp", "Tab", "ArrowDown");
    expect(await value("time")).toBe("15:15");
    await keys(app, "Alt+ArrowDown");
    await popup(true);
    await keys(app, "ArrowRight", "ArrowDown", "Enter");
    await popup(false);
    expect(await value("time")).toBe("15:30");
  },
  T,
);

test(
  "month, week and local date-time pickers navigate across year boundaries",
  async () => {
    for (const [id, initial, expected] of [
      ["month", "2026-12", "2027-01"],
      ["week", "2020-W53", "2021-W01"],
      ["local", "2026-12-31T23:15", "2027-01-01T23:15"],
    ] as const) {
      await app.eval(`document.getElementById("${id}").value="${initial}"`);
      await app.locator("#" + id).focus();
      await keys(app, "Alt+ArrowDown");
      await popup(true);
      await keys(app, "ArrowRight", "Enter");
      await popup(false);
      expect(await value(id)).toBe(expected);
    }
  },
  T,
);

test(
  "readonly, step any and unsupported Date setters honor DOM errors",
  async () => {
    const result = await app.eval(`(() => {
      const t = document.getElementById("time");
      const local = document.getElementById("local");
      const names = [];
      t.step = "any";
      t.readOnly = true;
      for(const act of [() => t.showPicker(), () => t.stepDown(), () => local.valueAsDate = new Date(), () => t.valueAsDate = {}]) {
        try { act() } catch (e) { names.push(e.name) }
      }
      t.readOnly = false;
      t.step = "900";
      t.valueAsNumber = NaN;
      return JSON.stringify([names, t.value, Number.isNaN(t.valueAsNumber), t.valueAsDate]);
    })()`);
    expect(JSON.parse(String(result))).toEqual([
      ["InvalidStateError", "InvalidStateError", "InvalidStateError", "TypeError"],
      "",
      true,
      null,
    ]);
  },
  T,
);

test(
  "Svelte bind:value follows segment edits",
  async () => {
    const svelte = await launch({
      app: "packages/test/fixtures/date-input/src/svelte.ts",
      window: [420, 240],
      label: "date-input-svelte",
    });
    try {
      await svelte.locator("#time").focus();
      await keys(svelte, ..."1430");
      await ui(svelte.locator("#echo")).toHaveText("14:30");
      await svelte.locator("#reset").click();
      await ui(svelte.locator("#echo")).toHaveText("21:45");
      expect(await svelte.eval("document.getElementById('time').value")).toBe("21:45");
      await svelte.expectNoErrors();
    } finally {
      await svelte.close();
    }
  },
  T,
);
