import { afterAll, expect, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

const hosts: SkApp[] = [];
afterAll(() => Promise.all(hosts.map((host) => host.close())));

test("offscreen flex geometry matches full layout across axis changes", async () => {
  for (const cull of [true, false]) {
    const host = await launch({
      app: "listperf",
      window: [760, 520],
      env: { SK_SCENARIO: "160", SK_NO_CACHE: "1", SK_NO_CULL: cull ? "0" : "1" },
    });
    hosts.push(host);
    await host.eval(`const sheet = document.createElement("style");
      sheet.textContent = [
        ".row { height: 24px; flex-shrink: 0 }",
        ".row[data-row='120'] { height: 14% }",
        ".row[data-row='121'] { min-height: 28px; max-height: 28px }",
        ".row[data-row='122'] { height: auto }",
        ".row[data-row='122'] .label { width: 20% }"
      ].join(" ");
      document.head.appendChild(sheet); "ok"`);
  }
  async function snapshot(host: SkApp, size?: { width: number; height: number }) {
    await host.eval(`(() => {
      globalThis.finished = false;
      const size = ${JSON.stringify(size)};
      if (size) __SK_WINDOW__.appWindow.setContentBounds(size);
      requestAnimationFrame(function check() {
        const bounds = __SK_WINDOW__.appWindow.getContentBounds();
        if (size && (Math.round(bounds.width) !== size.width || Math.round(bounds.height) !== size.height)) {
          requestAnimationFrame(check);
          return;
        }
        requestAnimationFrame(() => { finished = true; });
      });
    })()`);
    const deadline = Date.now() + 10_000;
    while (!(await host.eval("finished"))) {
      if (Date.now() > deadline) throw Error(`Resize to ${JSON.stringify(size)} did not complete`);
      await Bun.sleep(20);
    }
    return host.eval(`JSON.stringify([document.querySelector("#list").scrollHeight, ...[119,120,121,122].flatMap(i => {
      const row = document.querySelector('[data-row="' + i + '"]');
      return [row, row.querySelector(".label")].map(el => {
        const { x, y, width, height } = el.getBoundingClientRect();
        return [x, y, width, height];
      });
    })])`);
  }
  const snapshots = [];
  for (const [width, height] of [
    [760, 520],
    [760, 590],
    [640, 590],
    [640, 525],
    [760, 520],
  ] as const) {
    const [cached, reference] = await Promise.all(hosts.map((host) => snapshot(host, { width, height })));
    expect(cached).toBe(reference);
    snapshots.push(reference);
  }
  expect(snapshots[0]).not.toBe(snapshots[1]);
  expect(snapshots[0]).toBe(snapshots.at(-1));
  for (const host of hosts) {
    await snapshot(host);
    await host.eval(`const list = document.querySelector("#list");
      list.style.cssText = "flex: none; align-self: flex-start; height: 75%; aspect-ratio: 1.5";
      document.querySelectorAll(".row").forEach(row => row.style.height = "auto");
      document.querySelector('[data-row="119"] .label').style.width = "20%"; "ok"`);
  }
  const crossSizes = [];
  for (const size of [undefined, { width: 760, height: 600 }, { width: 760, height: 510 }]) {
    const [cached, reference] = await Promise.all(hosts.map((host) => snapshot(host, size)));
    expect(cached).toBe(reference);
    crossSizes.push(reference);
  }
  expect(crossSizes[0]).not.toBe(crossSizes[1]);
  for (const host of hosts) await host.expectNoErrors();
}, 60_000);
