export const trail: string[] = [];

function add(a: number, b: number): number {
  const sum = a + b;
  return sum;
}

export function handle(n: number): number {
  let order = { item: "Pears", count: n };
  let total = add(order.count, 1);
  total = add(total, 10);
  trail.push(`handled ${total}`);
  return total;
}

function soon(value: number): Promise<number> {
  return new Promise((resolve) => setTimeout(() => resolve(value), 30));
}

export async function load(id: number): Promise<void> {
  const asked = id * 2;
  const got = await soon(asked);
  trail.push(`loaded ${got}`);
}

export async function outer(): Promise<void> {
  await load(4);
  trail.push("outer");
}

export function fail(): never {
  throw new RangeError("out of stock");
}

export function survive(): void {
  try {
    fail();
  } catch {
    trail.push("survived");
  }
}

export function repeat(): void {
  for (let i = 0; i < 5; i++) {
    trail.push(`round ${i}`);
  }
}

export function closed(): void {
  trail.push("closed");
}

export function queue(): void {
  Promise.resolve().then(() => trail.push("job"));
  setTimeout(() => trail.push("timer"), 0);
  trail.push("queued");
}
