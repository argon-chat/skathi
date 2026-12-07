import { createApp, h } from "@skathi-native/runtime";
import type { Report } from "./report";

const fixture: { report: Report | null; error: string | null } = { report: null, error: null };
(globalThis as unknown as { __SK_TEST_WORKERS_STD__: typeof fixture }).__SK_TEST_WORKERS_STD__ = fixture;

const worker: Worker<null, Report> = new Worker(new URL("./std.worker.ts", import.meta.url), { type: "module" });
worker.onmessage = (event) => {
  fixture.report = event.data;
  worker.terminate();
};
worker.onerror = (event) => {
  fixture.error = event instanceof ErrorEvent ? event.message : "the worker did not load";
};
worker.postMessage(null);

createApp({ render: () => h("div", { id: "root" }, "workers-std") }).mount("#app");
