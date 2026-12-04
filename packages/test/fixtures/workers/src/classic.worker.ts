import { sum, type Answer, type Question } from "./sum";

declare const self: DedicatedWorkerGlobalScope<Question, Answer>;

self.onmessage = (event) => {
  const question = event.data;
  const answer: Answer = { from: "classic", echo: question, sum: sum(question.values) };
  self.postMessage(answer);
};
