export interface PrimesResult {
  count: number;
  ms: number;
}

export function countPrimes(limit: number): PrimesResult {
  const started = performance.now();
  const end = limit | 0;
  const composite = new Uint8Array(end + 1);
  let count = 0;
  for (let i = 2; i <= end; i++) {
    if (composite[i]) continue;
    count++;
    for (let j = i * i; j <= end; j += i) composite[j] = 1;
  }
  return { count, ms: performance.now() - started };
}
