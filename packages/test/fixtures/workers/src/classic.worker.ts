import { sum, type Answer, type WorkerScope } from "./sum";

declare const self: WorkerScope;

self.onmessage = (event) => {
  const answer: Answer = { from: "classic", echo: event.data, sum: sum(event.data.values) };
  self.postMessage(answer);
};
