import { createApp, h } from "@skathi-native/runtime";
import type { Ask, Held, Reply } from "./messages";

interface FakeNetwork {
  metered?: boolean | null;
}

// Defined by the host only with SK_NETWORK=fake.
declare const __SK_TEST_NETWORK__: (state: FakeNetwork) => void;

const state: { result: string | null; held: Worker<null, Held> | null } = { result: null, held: null };

const report = (work: Promise<unknown>) => {
  state.result = null;
  work.then(
    (result) => (state.result = JSON.stringify({ result })),
    (e: unknown) => (state.result = JSON.stringify({ failed: String(e) })),
  );
};

const io = () => new Worker<Ask, Reply>(new URL("./io.worker.ts", import.meta.url), { type: "module" });

function next<T>(worker: Pick<Worker<unknown, T>, "onmessage" | "onerror">): Promise<T> {
  return new Promise((resolve, reject) => {
    worker.onmessage = (event) => resolve(event.data);
    worker.onerror = (event) =>
      reject(new Error(event instanceof ErrorEvent ? event.message : "the worker did not load"));
  });
}

async function run(port: number, kind: "run" | "echo" = "run") {
  const worker = io();
  const replied = next(worker);
  worker.postMessage({ kind, port });
  const reply = await replied;
  worker.terminate();
  return reply;
}

async function listen() {
  const worker = io();
  const listening = next(worker);
  worker.postMessage({ kind: "listen" });
  await listening;
  const heard = next(worker);
  __SK_TEST_NETWORK__({ metered: true });
  const reply = await heard;
  worker.terminate();
  return reply;
}

async function hold() {
  const worker: Worker<null, Held> = new Worker(new URL("./held.worker.ts", import.meta.url), { type: "module" });
  state.held = worker;
  const held = next(worker);
  worker.postMessage(null);
  return held;
}

Object.assign(globalThis, {
  __SK_TEST_WORKERS_IO__: {
    get result() {
      return state.result;
    },
    run: (port: number) => report(run(port)),
    echo: (port: number) => report(run(port, "echo")),
    listen: () => report(listen()),
    hold: () => report(hold()),
    release: () => state.held?.terminate(),
  },
});

createApp({ render: () => h("div", { id: "ready" }, "workers-io") }).mount("#app");
