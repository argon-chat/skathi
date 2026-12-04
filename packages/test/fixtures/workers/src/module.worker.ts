import { sum, type Answer, type Question } from "./sum";

type Located = Answer & { offset: number; url: string };
declare const self: DedicatedWorkerGlobalScope<Question, Located>;

const offset = await Promise.resolve(100);

self.onmessage = (event) => {
  const question = event.data;
  const answer: Located = {
    from: "module",
    echo: question,
    sum: sum(question.values) + offset,
    offset,
    url: import.meta.url,
  };
  self.postMessage(answer);
};
