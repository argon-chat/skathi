import { afterAll, test } from "bun:test";
import { readFileSync } from "node:fs";
import { expect, launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/popover-click/src/main.ts",
  window: [480, 360],
  label: "popover-click",
});
afterAll(() => app.close());

const T = 30_000;

type State = {
  opened: number;
  measured: { trigger: number[]; content: number[] }[];
  focusLog: string[];
  active: string[];
};

async function state(): Promise<State> {
  const r = await app.eval("JSON.stringify(__SK_TEST_POPOVER__)");
  return JSON.parse(String(r?.value ?? r)) as State;
}

async function opened(n: number): Promise<State> {
  const deadline = Date.now() + 5_000;
  const trigger = await app.locator("#member").boundingBox();
  const content = app.locator("#content");
  let box = await content.boundingBox();
  while (box.y !== trigger.y + trigger.h + 4 && Date.now() < deadline) {
    await Bun.sleep(25);
    box = await content.boundingBox();
  }
  expect(box.x).toBe(trigger.x);
  expect(box.y).toBe(trigger.y + trigger.h + 4);
  expect(await app.eval("document.activeElement?.id")).toBe("content");
  const s = await state();
  expect(s.opened).toBe(n);
  expect(readFileSync(app.hostLog, "utf8")).not.toContain("FATAL");
  return s;
}

test(
  "a real click opens the popover, which focuses and measures itself, and the host lives",
  async () => {
    await app.locator("#member").click({ real: true });
    const s = await opened(1);
    expect(s.active).toEqual(["content"]);
    expect(s.focusLog).toEqual(["focus-member", "blur-member", "focus-content"]);
    const { trigger, content } = s.measured[0]!;
    expect(trigger[2]).toBe(160);
    expect(trigger[3]).toBe(36);
    expect(content[2]).toBe(200);
    expect(content[3]).toBeGreaterThan(0);
  },
  T,
);

test(
  "closing and opening it again from real clicks",
  async () => {
    await app.locator("#member").click({ real: true });
    await expect(app.locator("#content")).toHaveCount(0);
    await app.locator("#member").click({ real: true });
    const s = await opened(2);
    expect(s.measured[1]!.trigger[2]).toBe(160);
  },
  T,
);
