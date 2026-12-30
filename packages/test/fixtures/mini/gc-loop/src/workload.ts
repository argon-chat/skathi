export const iterations = 225000;

function capture(seed: number) {
  const box = { bytes: [seed, seed + 17] };
  return () => box.bytes[1]!;
}

function churn(count: number, read: () => number) {
  let left = [3];
  let right = [7];
  let checksum = 0;
  for (let i = 0; i < count; i++) {
    const choices = [[i], [i + 1], [i + 2], [i + 3], [i + 4]];
    checksum += left[0]! * 3 + right[0]! * 7;
    left = right;
    right = choices[i % 5]!;
  }
  return checksum + left[0]! + right[0]! + read();
}

export function synchronous(count: number) {
  const witness = { values: [count + 1] };
  const total = churn(count, capture(count));
  return total + witness.values[0]!;
}

function explode(seed: number) {
  throw { code: [seed] };
}

export async function nested(count: number) {
  const values = Array.from({ length: 3 }, (_, i) => [synchronous(count + i)]);
  const owners = new Map<number, number[]>();
  owners.set(2, values[1]!);
  let total = 0;
  owners.forEach((value, key) => {
    total += synchronous(count) + key + value[0]!;
  });
  const after = await new Promise<number>((resolve) => resolve(synchronous(count)));
  return "Nested " + (total + after + values[0]![0]! + values[2]![0]!);
}

export async function suspended() {
  const scratch = new Uint8Array(new ArrayBuffer(32768));
  scratch[30791] = 37;
  const kept = new Uint8Array(new ArrayBuffer(64));
  kept[63] = scratch[30791]!;
  const read = capture(11);
  const catchOnly = { token: [19] };
  const timer = await new Promise<number>((resolve) => setTimeout(() => resolve(5), 50));
  const parts = [3, 5, 7].map((n) => [synchronous(n)]);
  try {
    await Promise.reject({ reason: [timer] });
    return "Unexpected success";
  } catch (reason) {
    const rejected = (reason as { reason: number[] }).reason[0]!;
    try {
      explode(read() + rejected);
    } catch (error) {
      const code = (error as { code: number[] }).code[0]!;
      return "Resumed " + (code + kept[63]! + catchOnly.token[0]! + parts[0]![0]! + parts[1]![0]! + parts[2]![0]!);
    }
    return "Missed exception";
  }
}
