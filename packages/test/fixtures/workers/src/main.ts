import { createApp, h } from "@skathi-native/runtime";
import ImportedWorker from "./imported.worker.ts?worker";
import type { Question } from "./sum";

interface WorkerLike {
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: { message: string }) => void) | null;
  postMessage(message: unknown): void;
  terminate(): void;
}
declare const Worker: new (url: string | URL, options?: { type?: "classic" | "module"; name?: string }) => WorkerLike;

function ask(worker: WorkerLike, values: number[]): Promise<unknown> {
  return new Promise((resolve, reject) => {
    worker.onmessage = (event) => resolve(event.data);
    worker.onerror = (event) => reject(new Error(event.message));
    const question: Question = { values, tag: "structured", nested: { list: values } };
    worker.postMessage(question);
  });
}

const fixture: { results: Record<string, unknown>; error: string | null; done: boolean } = {
  results: {},
  error: null,
  done: false,
};
(globalThis as unknown as { __SK_TEST_WORKERS__: typeof fixture }).__SK_TEST_WORKERS__ = fixture;

async function run(): Promise<void> {
  const workers: [string, WorkerLike][] = [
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
