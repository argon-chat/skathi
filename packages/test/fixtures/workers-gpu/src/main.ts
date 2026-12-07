import { createApp, h } from "@skathi-native/runtime";
import type { Outcome } from "./messages";

const fixture: {
  result: { values: number[]; workgroup: number; validation: string | null } | null;
  error: string | null;
} = { result: null, error: null };
(globalThis as unknown as { __SK_TEST_WORKERS_GPU__: typeof fixture }).__SK_TEST_WORKERS_GPU__ = fixture;

const worker: Worker<number, Outcome> = new Worker(new URL("./gpu.worker.ts", import.meta.url), { type: "module" });
worker.onmessage = (event) => {
  const outcome = event.data;
  if ("failed" in outcome) fixture.error = outcome.failed;
  else {
    const { bytes, workgroup, validation } = outcome;
    fixture.result = { values: [...new Uint32Array(bytes)], workgroup, validation };
  }
  worker.terminate();
};
worker.onerror = (event) => {
  fixture.error = event instanceof ErrorEvent ? event.message : "the worker did not load";
};
worker.postMessage(12);

createApp({ render: () => h("div", { id: "root" }, "workers-gpu") }).mount("#app");
