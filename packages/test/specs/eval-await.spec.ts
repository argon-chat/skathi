import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/text-transition/src/main.ts",
  window: [640, 560],
  label: "eval-await",
});
afterAll(() => app.close());

const later = (js: string) => `new Promise((done, fail) => setTimeout(() => ${js}, 150))`;

test("await answers with what the promise settles to, and later commands do not wait for it", async () => {
  const order: string[] = [];
  const slow = app.eval(later("done({ a: 1 })"), { await: true }).then((v) => (order.push("slow"), v));
  expect(await app.eval("6 * 7").then((v) => (order.push("fast"), v))).toBe(42);
  expect(await slow).toEqual({ a: 1 });
  expect(order).toEqual(["fast", "slow"]);
  expect(await app.eval("5", { await: true })).toBe(5);
  expect(await app.eval("(async () => 'made')()", { await: true })).toBe("made");
});

test("a rejection, a throw and a promise that never settles are errors", async () => {
  await expect(app.eval(later("fail(new TypeError('late'))"), { await: true })).rejects.toThrow("TypeError: late");
  await expect(app.eval("(() => { throw new Error('now') })()", { await: true })).rejects.toThrow("Error: now");
  await expect(app.eval("globalThis.never = new Promise(() => {})", { await: true, timeoutMs: 300 })).rejects.toThrow(
    "did not settle within 300ms",
  );
  expect(await app.eval("1 + 1")).toBe(2);
  await app.expectNoErrors();
});
