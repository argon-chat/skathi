export function bound(values: Int32Array, n: number): number {
  let total = 0;
  for (let i = 0; i < n; i++) total = (total + values[i]! + i) | 0;
  return total;
}

export function countdown(left: number): number {
  let steps = 0;
  while (left > steps) steps = Math.imul(steps + 1, 3);
  return steps;
}

export function stores(out: number[], registers: number[], by: number): void {
  for (let i = 0; i < out.length; i++) {
    out[i] = (i * by) | 0;
    registers[i & 31] = out[i]! + 1;
  }
}

export function callbacks(rows: number[][], seen: Set<number>[], names: string[]): number {
  let total = 0;
  for (const row of rows) row.forEach((v) => (total = (total + v) | 0));
  const widths = rows.map((row) => row.reduce((sum, v) => sum + v, 0));
  for (const set of seen) set.forEach((v) => (total += v));
  for (const name of names) [1, 2].forEach((v) => (total += v + name.length));
  rows.forEach((row) => console.log(row.length));
  return total + widths.length + names.filter((name) => name.length > 2).length;
}

export function guarded(values: Int32Array): number {
  let total = 0;
  for (let i = 0; i < values.length; i++) {
    try {
      total = (total + values[i]!) | 0;
    } catch (error) {
      console.error(error);
    }
  }
  try {
    for (let i = 0; i < values.length; i++) total = (total * 31 + values[i]!) | 0;
  } catch {
    total = -1;
  }
  return total;
}

// Nothing below may be reported.
export function integerBound(values: Int32Array, n: number): number {
  const end = n | 0;
  let total = 0;
  for (let i = 0; i < end; i++) total = (total + values[i]! + i) | 0;
  return total;
}

export function indexOnly(values: Int32Array, n: number): number {
  let total = 0;
  for (let i = 0; i < n; i++) total = (total + values[i + 1]!) | 0;
  return total;
}

export function calls(out: number[], n: number, next: () => number): void {
  for (let i = 0; i < n; i++) out[i] = next() + i;
}

export function typed(out: Int32Array, names: string[], count?: number): void {
  for (let i = 0; i < out.length; i++) out[i] = i;
  for (let i = 0; i < (count ?? 0); i++) names[i] = "";
  const fixed: number[] = [0, 0];
  for (let i = 0; i < 4; i++) fixed[0] = i;
}

export function nested(values: number[], rows: number): number {
  let total = 0;
  for (let r = 0; r < rows; r++)
    for (let i = 0; i < values.length; i++) {
      try {
        total = (total + values[i]!) | 0;
      } catch {
        total = 0;
      }
    }
  return total;
}
