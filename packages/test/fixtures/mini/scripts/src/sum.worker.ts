import { Runtime } from "skathi:runtime";

declare const self: DedicatedWorkerGlobalScope<{ values: number[] }, { answer: number; name: string }>;

self.onmessage = ({ data }) => {
  const answer = Runtime.isAot() ? data.values[0]! + data.values[1]! : -1;
  self.postMessage({ answer, name: self.name });
};
