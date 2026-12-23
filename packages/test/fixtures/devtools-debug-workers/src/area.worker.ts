import { area } from "./area";

type Task = { width: number } | { fail: true } | { spin: true };
declare const self: DedicatedWorkerGlobalScope<Task, string>;

let done = 0;

self.onmessage = (event) => {
  const task = event.data;
  if ("fail" in task) throw new RangeError("no such task");
  if ("spin" in task) while (task.spin) done += 0;
  if ("width" in task) {
    const total = area(task.width, 10);
    done += 1;
    self.postMessage(`area ${total}, task ${done}`);
  }
};

self.postMessage("ready");
