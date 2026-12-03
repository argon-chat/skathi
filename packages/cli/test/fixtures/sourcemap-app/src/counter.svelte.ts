type Step = { by: number; note: string };

export const counter = $state<{ value: number; last: Step | null }>({ value: 0, last: null });

export function step(by: number, note: string = "шаг"): void {
  const next: Step = { by, note };
  counter.last = next;
  if (counter.value + by < 1000) counter.value += by;
  else throw new Error("sk-map-rune-token " + note.length);
}
