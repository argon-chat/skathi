import { afterAll, expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/beforeinput/src/main.ts",
  window: [500, 400],
  label: "validity",
});
afterAll(() => app.close());

async function js(code: string): Promise<unknown> {
  return JSON.parse(
    String(
      await app.eval(`JSON.stringify((()=>{
        const el = (tag, attrs = {}, parent = document.body) => {
          const n = document.createElement(tag);
          for (const [k,v] of Object.entries(attrs)) n.setAttribute(k,v);
          parent.appendChild(n);
          return n;
        };
        ${code}
      })())`),
    ),
  ) as unknown;
}

test("ValidityState is live, constraint flags are independent and custom errors can be cleared", async () => {
  expect(
    await js(`
        const f = el("form"),
          n = el("input", { required: "", type: "email" }, f),
          v = n.validity;
        const r = {
          live: [v instanceof ValidityState, n.validity === v, n.willValidate],
          required: [v.valueMissing, n.checkValidity(), n.validationMessage.length > 0],
        };
        n.value = "x";
        r.email = [v.valueMissing, v.typeMismatch];
        n.multiple = true;
        n.value = "a@example.net, b@example.net";
        r.multiple = v.valid;
        n.type = "url";
        n.value = "/relative";
        r.relativeUrl = v.typeMismatch;
        n.value = "https://example.net";
        r.absoluteUrl = v.valid;
        n.type = "text";
        n.pattern = "[\\\\p{Letter}&&\\\\p{ASCII}]+";
        n.value = "bç";
        r.unicodeSets = v.patternMismatch;
        n.value = "abc";
        r.wholeValue = v.valid;
        n.value = "!abc!";
        r.anchored = v.patternMismatch;
        n.pattern = "[";
        r.invalidPattern = v.valid;
        n.setCustomValidity("custom");
        r.custom = [v.customError, f.checkValidity()];
        n.setCustomValidity("");
        r.cleared = [v.valid, f.checkValidity()];
        f.remove();
        return r;
      `),
  ).toEqual({
    live: [true, true, true],
    required: [true, false, true],
    email: [false, true],
    multiple: true,
    relativeUrl: true,
    absoluteUrl: true,
    unicodeSets: true,
    wholeValue: true,
    anchored: true,
    invalidPattern: true,
    custom: [true, false],
    cleared: [true, true],
  });
});

test("barred controls, required choices and external radio groups use the live form owner", async () => {
  expect(
    await js(`
        const f = el("form", { id: "f-owner" }),
          set = el("fieldset", { disabled: "" }, f),
          l = el("legend", {}, set),
          active = el("input", { required: "" }, l),
          off = el("input", { required: "" }, set),
          hidden = el("input", { type: "hidden", required: "" }, f),
          list = el("datalist", {}, f),
          nested = el("input", { required: "" }, list),
          ta = el("textarea", { required: "", readonly: "" }, f);
        const r = {
          candidates: [active, off, hidden, nested, ta].map(n => n.willValidate),
          missingLegend: f.checkValidity(),
        };
        active.value = "x";
        r.filledLegend = f.checkValidity();
        const c = el("input", { type: "checkbox", required: "" }, f);
        r.unchecked = c.validity.valueMissing;
        c.checked = true;
        const a = el("input", { type: "radio", name: "choice", required: "" }, f),
          b = el("input", { type: "radio", name: "choice", form: "f-owner" });
        r.groupMissing = b.validity.valueMissing;
        b.checked = true;
        r.groupSelected = [a.validity.valid, f.checkValidity()];
        const s = el("select", { required: "" }, f);
        el("option", { value: "" }, s);
        el("option", { value: "b" }, s);
        r.placeholder = s.validity.valueMissing;
        s.value = "b";
        r.selection = s.validity.valid;
        s.value = "";
        s.multiple = true;
        r.multiple = s.validity.valid;
        b.remove();
        f.remove();
        return r;
      `),
  ).toEqual({
    candidates: [true, false, false, false, false],
    missingLegend: false,
    filledLegend: true,
    unchecked: true,
    groupMissing: true,
    groupSelected: [true, true],
    placeholder: true,
    selection: true,
    multiple: true,
  });
});

test("numeric controls use the attribute step base, date units and wrapping times", async () => {
  expect(
    await js(`
        const f = el("form");
        const cases = [
          ["number", "1", "2", "4"],
          ["date", "2024-02-28", "2", "2024-02-29"],
          ["month", "2020-12", "2", "2021-01"],
          ["week", "1970-W01", "2", "1970-W02"],
          ["time", "00:00", "60", "00:00:30"],
          ["datetime-local", "2024-01-01T23:59", "120", "2024-01-02T00:00"],
        ];
        const r = cases.map(([type, value, step, x]) => {
          const n = el("input", { type, value, step }, f);
          n.value = x;
          const v = n.validity;
          const mismatch = v.stepMismatch;
          n.min = x;
          const exact = v.valid;
          n.min = "";
          n.step = "any";
          return [mismatch, exact, v.valid];
        });
        const n = el("input", { type: "time", min: "21:00", max: "05:00" }, f);
        n.value = "12:00";
        r.push([n.validity.rangeUnderflow, n.validity.rangeOverflow, n.matches(":out-of-range")]);
        n.value = "01:00";
        const slider = el("input", { type: "range", min: "0", max: "10" }, f);
        slider.value = "42";
        r.push([n.matches(":in-range"), slider.validity.valid, slider.matches(":in-range")]);
        f.remove();
        return r;
      `),
  ).toEqual(Array.from({ length: 8 }, () => [true, true, true]));
});

test("invalid events block submission, support cancellation and respect both bypass flags", async () => {
  expect(
    await js(`
        const f = el("form"),
          n = el("input", { required: "" }, f),
          btn = el("button", { type: "submit" }, f);
        let submitted = 0,
          captured = 0,
          bubbled = 0,
          cancelled = 0;
        f.addEventListener("submit", (e) => {
          e.preventDefault();
          submitted++;
        });
        f.addEventListener("invalid", () => captured++, true);
        f.addEventListener("invalid", () => bubbled++);
        n.addEventListener("invalid", (e) => {
          if (e.cancelable && !e.bubbles) cancelled++;
          e.preventDefault();
        });
        const r = [n.matches(":user-invalid"), f.reportValidity(), document.activeElement === n];
        f.requestSubmit();
        r.push(submitted, n.matches(":user-invalid"));
        btn.formNoValidate = true;
        f.requestSubmit(btn);
        r.push(submitted);
        f.noValidate = true;
        f.requestSubmit();
        r.push(submitted);
        r.push(captured, bubbled, cancelled);
        f.remove();
        return r;
      `),
  ).toEqual([false, false, false, 0, true, 1, 2, 2, 0, 2]);
});

test("user edits update the control and its containing fieldset and form before blur", async () => {
  expect(
    await js(`
        const css = document.createElement("style");
        css.textContent =
          "#checks:invalid { opacity:.4 } #fields:invalid { opacity:.5 } #edit:placeholder-shown { opacity:.6 } #edit:invalid:not(:placeholder-shown) { opacity:.7 } #edit:user-invalid { opacity:.8 !important } #edit:user-valid { opacity:.9 }";
        document.head.appendChild(css);
        const f = el("form", {
          id: "checks",
          style: "position:fixed;left:40px;top:40px;width:300px;height:120px;background:white;z-index:500",
        });
        const box = el("fieldset", { id: "fields" }, f);
        const n = el(
          "input",
          {
            id: "edit",
            minlength: "3",
            required: "",
            placeholder: "Type",
            style: "width:150px;height:32px",
          },
          box,
        );
        n.value = "x";
        const v = n.validity.tooShort;
        n.value = "";
        globalThis.readChecks = () => [f, box, n].map((x) => Number(getComputedStyle(x).opacity));
        globalThis.cleanChecks = () => {
          css.remove();
          f.remove();
        };
        return [v, n.matches(":placeholder-shown")];
      `),
  ).toEqual([false, true]);
  try {
    expect(await js("return readChecks();")).toEqual([0.4, 0.5, 0.6]);
    await app.locator("#edit").type("a");
    expect(
      await js(
        'const n=document.getElementById("edit");return [n.validity.tooShort,n.matches(":user-invalid"),readChecks()]',
      ),
    ).toEqual([true, false, [0.4, 0.5, 0.7]]);
    expect(
      await js('const n=document.getElementById("edit"); n.blur();return [n.matches(":user-invalid"),readChecks()]'),
    ).toEqual([true, [0.4, 0.5, 0.8]]);
    expect(
      await js(
        'const n=document.getElementById("edit"); n.value="okay";return [n.matches(":user-valid"),readChecks()]',
      ),
    ).toEqual([true, [1, 1, 0.9]]);
  } finally {
    await js("cleanChecks();return 0;");
  }
});

test("typed numbers move through both range selectors and expose bad input", async () => {
  await js(`
        const sheet = document.createElement("style");
        sheet.textContent =
          "#hikers:in-range {opacity:.7} #hikers:out-of-range {opacity:.4} #hikers:valid {width:160px}";
        document.head.appendChild(sheet);
        const n = el("input", {
          id: "hikers",
          type: "number",
          min: "1",
          max: "9",
          style: "position:fixed;left:40px;top:80px;height:32px;z-index:500",
        });
        globalThis.rangeState = () => [
          Number(getComputedStyle(n).opacity),
          n.validity.valid,
          n.validity.badInput,
        ];
        globalThis.removeRange = () => {
          n.remove();
          sheet.remove();
        };
        return true;
      `);
  try {
    await app.locator("#hikers").type("2");
    expect(await js("return rangeState()")).toEqual([0.7, true, false]);
    await app.locator("#hikers").type("2");
    expect(await js("return rangeState()")).toEqual([0.4, false, false]);
    await app.locator("#hikers").type("x");
    expect(await js('return document.getElementById("hikers").value')).toBe("22");
    await app.locator("#hikers").type("e");
    expect(await js("return rangeState()")).toEqual([0.7, false, true]);
    expect(await js('return document.getElementById("hikers").value')).toBe("");
    await app.locator("#hikers").type("1");
    expect(await js("return rangeState()")).toEqual([0.4, false, false]);
  } finally {
    await js("removeRange(); return 0;");
  }
});

test("lowering maxlength flags a user edit but excludes assigned values", async () => {
  await js(`
        el("textarea", {
          id: "length",
          style: "position:fixed;left:40px;top:60px;width:200px;height:60px;z-index:500",
        });
        return true;
      `);
  try {
    await app.locator("#length").type("abc");
    expect(
      await js(`
        const n = document.getElementById("length");
        n.maxLength = 2;
        const tooLong = n.validity.tooLong;
        n.value = "abcdef";
        return [tooLong, n.validity.tooLong];
      `),
    ).toEqual([true, false]);
  } finally {
    await js('document.getElementById("length").remove();return 0;');
  }
});

test("reportValidity focuses the first failing control and paints the message beside it", async () => {
  try {
    expect(
      await js(`
        const f = el("form", {
          id: "report",
          style: "position:fixed;left:20px;top:40px;width:440px;height:205px;background:white;z-index:500",
        });
        const a = el("input", { id: "first-bad", required: "", style: "height:36px;width:160px" }, f);
        el("input", { required: "", style: "position:absolute;top:120px;height:32px" }, f);
        return [f.reportValidity(), document.activeElement === a, a.validationMessage.length > 0];
      `),
    ).toEqual([false, true, true]);
    if (SCREENSHOTS) {
      const scale = Number(await app.eval("devicePixelRatio"));
      const shot = readPng(await app.screenshot());
      const [r, g, b] = shot.at(Math.floor(25 * scale), Math.floor(92 * scale));
      expect(Math.max(r, g, b)).toBeLessThan(110);
    }
  } finally {
    await js('document.getElementById("report").remove();return 0;');
  }
});
