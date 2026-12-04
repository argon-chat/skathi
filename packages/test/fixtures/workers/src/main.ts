import { createApp, h } from "@skathi-native/runtime";
import ImportedWorker from "./imported.worker.ts?worker";
import type { Answer, Question } from "./sum";

function ask(worker: Worker<Question, Answer>, values: number[]): Promise<Answer> {
  return new Promise((resolve, reject) => {
    worker.onmessage = (event) => resolve(event.data);
    worker.onerror = (event) =>
      reject(new Error(event instanceof ErrorEvent ? event.message : "the worker did not load"));
    worker.postMessage({ values, tag: "structured", nested: { list: values } });
  });
}

const fixture: { results: Record<string, Answer>; error: string | null; done: boolean } = {
  results: {},
  error: null,
  done: false,
};
(globalThis as unknown as { __SK_TEST_WORKERS__: typeof fixture }).__SK_TEST_WORKERS__ = fixture;

async function run(): Promise<void> {
  const workers: [string, Worker<Question, Answer>][] = [
    ["classic", new Worker(new URL("./classic.worker.ts", import.meta.url))],
    ["module", new Worker(new URL("./module.worker.ts", import.meta.url), { type: "module" })],
    ["imported", new ImportedWorker({ name: "imported" })],
  ];
  for (const [name, worker] of workers) {
    fixture.results[name] = await ask(worker, [1, 2, 3]);
    worker.terminate();
  }
}

run().then(
  () => (fixture.done = true),
  (e: unknown) => (fixture.error = String(e)),
);

createApp({ render: () => h("div", { id: "root" }, "workers") }).mount("#app");
