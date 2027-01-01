// Copied into each starter. The driver reads the title between phases, outside the measured intervals.
export function measure(grid: boolean) {
  const controls = document.querySelectorAll<HTMLElement>(grid ? ".slot" : ".button");
  const frames = 144;
  const samples: number[] = [];
  let previous = 0;
  let geometry = "";
  let patternA = 0;
  let patternB = 0;

  function fail(reason: string) {
    document.title = "Pair error " + reason;
  }

  function state(step: number) {
    if (grid) {
      const expected = step % 2 ? "B" : "A";
      if (document.querySelector(".slot.shown")?.textContent?.trim() !== expected) return false;
      const lit = document.querySelectorAll(".step.on").length;
      if (step === 0) patternA = lit;
      if (step === 1) patternB = lit;
      return lit > 0 && (step % 2 ? lit === patternB && lit !== patternA : lit === patternA);
    }
    return document.querySelector(".count")?.textContent === step + (step === 1 ? " click" : " clicks");
  }

  function sample() {
    const now = performance.now();
    if (previous) samples.push(Math.round((now - previous) * 1000));
    previous = now;
  }

  function idle() {
    sample();
    if (samples.length < frames) requestAnimationFrame(idle);
    else if (!state(frames)) fail("idle state");
    else document.title = "Pair idle " + JSON.stringify(samples);
  }

  function active() {
    sample();
    const step = samples.length;
    if (!state(step)) return fail("update " + step);
    if (step < frames) {
      controls[grid ? (step + 1) % 2 : 0]!.click();
      requestAnimationFrame(active);
    } else {
      document.title = "Pair active " + JSON.stringify({ geometry, patternA, patternB, samples });
      samples.length = 0;
      previous = 0;
      setTimeout(() => requestAnimationFrame(idle), 1500);
    }
  }

  function ready() {
    const last = document.querySelector(grid ? ".row:last-child .step:last-child" : ".hint");
    if (!last || !controls[0] || (!grid && !last.textContent?.includes("assets/hello.txt"))) {
      requestAnimationFrame(ready);
      return;
    }
    const boxes = [controls[0], last].map((node) => node.getBoundingClientRect());
    if (!boxes.every((box) => box.width > 0 && box.height > 0)) {
      requestAnimationFrame(ready);
      return;
    }
    if (!state(0) || (grid && document.querySelectorAll(".step").length !== 96)) return fail("initial state");
    geometry = boxes.map((b) => [b.x, b.y, b.width, b.height].join(",")).join("/");
    document.title = "Compare ready";
    setTimeout(() => requestAnimationFrame(active), 500);
  }
  requestAnimationFrame(ready);
}
