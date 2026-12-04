import { expect, test } from "bun:test";
import type { Event } from "@sentry/core";
import { EventBudget } from "../src/budget";

const error = (value: string): Event => ({ exception: { values: [{ type: "TypeError", value }] } });

test("keeps the first events of a fingerprint per minute and drops the rest", () => {
  const budget = new EventBudget(5);
  const kept = Array.from({ length: 8 }, () => budget.admit(error("x is undefined"), 1_000));
  expect(kept.filter(Boolean)).toHaveLength(5);
  expect(budget.admit(error("y is undefined"), 1_000)).toBe(true);
  expect(budget.admit(error("x is undefined"), 61_000)).toBe(true);
});

test("counts a custom fingerprint as one key whatever the message", () => {
  const budget = new EventBudget(1);
  expect(budget.admit({ ...error("a"), fingerprint: ["db"] }, 0)).toBe(true);
  expect(budget.admit({ ...error("b"), fingerprint: ["db"] }, 0)).toBe(false);
});
