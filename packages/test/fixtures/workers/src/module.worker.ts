import { sum, type Answer, type Question } from "./sum";

declare const self: DedicatedWorkerGlobalScope;

const offset = await Promise.resolve(100);

self.onmessage = (event) => {
  const question = event.data as Question;
  const answer: Answer & { offset: number; url: string } = {
    from: "module",
    echo: question,
    sum: sum(question.values) + offset,
    offset,
    url: import.meta.url,
  };
  self.postMessage(answer);
};
