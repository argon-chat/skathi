import { sum, type Answer, type Question } from "./sum";

declare const self: DedicatedWorkerGlobalScope;

self.onmessage = (event) => {
  const question = event.data as Question;
  const answer: Answer & { name: string } = {
    from: "imported",
    echo: question,
    sum: sum(question.values) * 2,
    name: self.name,
  };
  self.postMessage(answer);
};
