import { sum, type Answer, type WorkerScope } from "./sum";

declare const self: WorkerScope;

const offset = await Promise.resolve(100);

self.onmessage = (event) => {
  const answer: Answer & { offset: number; url: string } = {
    from: "module",
    echo: event.data,
    sum: sum(event.data.values) + offset,
    offset,
    url: import.meta.url,
  };
  self.postMessage(answer);
};
