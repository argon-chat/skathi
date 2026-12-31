interface Item {
  code: number;
}

const witnesses: WeakRef<object>[] = [];

function owners() {
  let slot: Item = { code: 0 };
  return {
    inherited: {} as Partial<Item>,
    accessor: {} as { current?: Item },
    field: { value: { code: 0 } },
    list: [{ code: 0 }],
    added: [] as Item[],
    map: new Map<Item, Item>(),
    read: () => slot,
    write: (value: Item) => {
      slot = value;
    },
    settled: Promise.withResolvers<Item>(),
    pending: Promise.withResolvers<number>(),
    reply: Promise.resolve(0),
    bytes: new Uint8Array(256),
  };
}

let old = owners();

function item(code: number): Item {
  const value = { code };
  witnesses.push(new WeakRef(value));
  return value;
}

export function write() {
  witnesses.length = 0;
  old.field.value = item(11);
  old.list[0] = item(12);
  old.added.push(item(13));
  old.map.set(item(14), item(15));
  old.write(item(16));
  old.settled.resolve(item(17));
  const held = item(18);
  old.reply = old.pending.promise.then((n) => held.code + n);
  old.bytes[255] = 19;
  witnesses.push(new WeakRef(old.bytes.buffer));
  Object.setPrototypeOf(old.inherited, item(21));
  const captured = item(22);
  Object.defineProperty(old.accessor, "current", { get: () => captured });
  return "Stored " + witnesses.length;
}

function reuse() {
  let check = 0;
  for (let i = 0; i < 128; i++) {
    const other = { code: i + 100 };
    check += other.code;
  }
  return check;
}

function survivors() {
  let live = 0;
  for (let i = 0; i < witnesses.length; i++) {
    if (witnesses[i]!.deref() !== undefined) live++;
  }
  return live;
}

export async function verify() {
  const checksum = reuse();
  const live = survivors();
  const values = [old.field.value.code, old.list[0]!.code, old.added[0]!.code];
  old.map.forEach((value, key) => values.push(key.code, value.code));
  values.push(old.read().code, (await old.settled.promise).code);
  old.pending.resolve(100);
  values.push(await old.reply);
  const buffer = old.bytes.buffer;
  if (buffer !== witnesses[8]!.deref()) throw "Lost backing buffer";
  const alias = new Uint8Array(buffer);
  values.push(alias[255]!);
  alias[255] = 20;
  values.push(old.bytes[255]!);
  if (Object.getPrototypeOf(old.inherited) !== witnesses[9]!.deref() || old.accessor.current !== witnesses[10]!.deref())
    throw "Lost prototype or getter capture";
  values.push(old.inherited.code!, old.accessor.current!.code);
  return "Live " + live + " / " + checksum + " / " + values.join(",");
}

export function release() {
  const same = witnesses[0]?.deref() === old.field.value;
  old = owners();
  const transient = new WeakRef({ code: 73 });
  witnesses.push(transient);
  reuse();
  return same && witnesses[0]!.deref() !== undefined && transient.deref()?.code === 73 ? "Reset" : "Lost during reset";
}

export function audit() {
  reuse();
  return "Remaining " + survivors();
}
