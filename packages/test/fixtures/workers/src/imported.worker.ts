import { sum, type Answer, type Question } from "./sum";

type Named = Answer & { name: string };
declare const self: DedicatedWorkerGlobalScope<Question, Named>;

self.onmessage = (event) => {
  const question = event.data;
  const answer: Named = {
    from: "imported",
    echo: question,
    sum: sum(question.values) * 2,
    name: self.name,
  };
  self.postMessage(answer);
};
