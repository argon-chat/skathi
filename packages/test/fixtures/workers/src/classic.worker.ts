import { sum, type Answer, type Question } from "./sum";

declare const self: DedicatedWorkerGlobalScope;

self.onmessage = (event) => {
  const question = event.data as Question;
  const answer: Answer = { from: "classic", echo: question, sum: sum(question.values) };
  self.postMessage(answer);
};
