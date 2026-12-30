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

export async function nested(count: number, collections?: () => number) {
  const trace: string[] = [];
  function run(site: string) {
    const before = collections?.();
    const sum = synchronous(count + trace.length);
    trace.push(collections && collections() === before ? "missed " + site : site);
    return sum;
  }
  const values = Array.from({ length: 3 }, () => [run("from")]);
  const mapped = values.map((value, i, receiver) => {
    if (i === 0) {
      receiver[0] = [11];
      receiver[1] = [17];
      receiver.push([19]);
    }
    return [run("map") + value[0]!];
  });
  const owners = new Map<number, number[]>();
  owners.set(2, mapped[1]!);
  let total = 0;
  owners.forEach((value, key, receiver) => {
    receiver.delete(key);
    if (key === 2) receiver.set(3, [23]);
    total += run("forEach") + key + value[0]!;
    if (receiver !== owners) trace.push("wrong Map");
  });
  const marker = {
    token: [29],
    get current() {
      return run("get") + this.token[0]!;
    },
    set current(value: number) {
      this.token[0] = run("set") + value;
    },
  };
  marker.current = marker.current;
  total += await new Promise<number>((resolve) => resolve(run("executor")));
  total += run("resume");
  total += await {
    then(resolve: (value: number) => void) {
      resolve(run("thenable"));
    },
  };
  try {
    await Promise.resolve().then(() =>
      Promise.resolve().then(() => {
        total += run("microtask");
        return Promise.reject(marker);
      }),
    );
  } catch (reason) {
    total += run("reject");
    try {
      try {
        throw reason;
      } finally {
        total += run("finally");
      }
    } catch (error) {
      trace.push(error === marker ? "same" : "different");
    }
  }
  return [trace.join(","), total, marker.token[0], mapped.length, mapped[0]![0], mapped[2]![0]].join("|");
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
