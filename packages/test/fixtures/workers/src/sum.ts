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
