import { sum, type Answer, type WorkerScope } from "./sum";

declare const self: WorkerScope;

self.onmessage = (event) => {
  const answer: Answer & { name: string } = {
    from: "imported",
    echo: event.data,
    sum: sum(event.data.values) * 2,
    name: self.name,
  };
  self.postMessage(answer);
};
