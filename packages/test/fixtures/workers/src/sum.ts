export function sum(values: readonly number[]): number {
  return values.reduce((total, value) => total + value, 0);
}

export interface Question {
  values: number[];
  tag: string;
  nested: { list: number[] };
}

export interface Answer {
  from: string;
  echo: Question;
  sum: number;
}

/** What a worker script sees as `self`. */
export interface WorkerScope {
  name: string;
  onmessage: ((event: MessageEvent<Question>) => void) | null;
  postMessage(message: unknown): void;
}
