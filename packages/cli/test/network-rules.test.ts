import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { allows, parseDest, parseRule } from "../network-rules";

// The host's tests run the same table (crates/sk-app/src/permissions/network.rs).
const table = JSON.parse(
  readFileSync(join(import.meta.dir, "../../../crates/sk-app/src/permissions/network_rules.json"), "utf8"),
) as {
  malformed: string[];
  badHosts: string[];
  cases: { rules: string[]; allow: [string, number][]; deny: [string, number][] }[];
};

test("rules and destinations read and match as the host reads them", () => {
  for (const rule of table.malformed) expect([rule, parseRule(rule)]).toEqual([rule, null]);
  for (const host of table.badHosts) expect([host, parseDest(host)]).toEqual([host, null]);
  for (const c of table.cases) {
    const rules = c.rules.flatMap((r) => parseRule(r) ?? []);
    for (const [want, pairs] of [
      [true, c.allow],
      [false, c.deny],
    ] as const) {
      for (const [host, port] of pairs) {
        const dest = parseDest(host);
        expect(dest).not.toBeNull();
        expect([c.rules, host, port, rules.some((r) => allows(r, dest!, port))]).toEqual([c.rules, host, port, want]);
      }
    }
  }
});
