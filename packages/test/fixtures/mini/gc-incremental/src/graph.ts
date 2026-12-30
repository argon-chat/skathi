interface Ring {
  code: number;
  next: Ring | null;
}

function pair(code: number): Ring {
  const first: Ring = { code, next: null };
  first.next = { code: code * 3, next: first };
  return first;
}

function initialise() {
  const bank: { entry: Ring }[] = [];
  for (let i = 0; i < 4096; i++) bank.push({ entry: pair(i + 1) });
  const list: Ring[] = [];
  const map = new Map<number, Ring>();
  for (let i = 0; i < 8; i++) {
    list.push(pair(i + 11));
    map.set(i, pair(i + 91));
  }
  return { bank, list, map, record: { value: pair(81) }, ring: pair(101), turn: 0 };
}

const graph = initialise();

export function mutate() {
  for (let i = 0; i < 8; i++) {
    const n = ++graph.turn;
    const source = (n * 17) % graph.bank.length;
    const index = n % 8;
    graph.record.value = graph.bank[source]!.entry;
    graph.bank[source] = { entry: pair(10000 + n) };
    graph.list[index] = pair(20000 + n);
    graph.map.set(index, pair(30000 + n));
    graph.ring.next = { code: 40000 + n, next: graph.ring };
  }
  return "Wrote " + graph.turn;
}

function sample(value: Ring) {
  if (value.next!.next !== value) throw "Broken cycle";
  return value.code * 5 + value.next!.code;
}

export function inspectGraph() {
  let total = sample(graph.record.value) + sample(graph.ring);
  for (let i = 0; i < graph.list.length; i++) {
    total += sample(graph.list[i]!) * (i + 1) + sample(graph.map.get(i)!) * (i + 3);
  }
  for (let i = 0; i < graph.bank.length; i++) {
    total += (i + 5) * sample(graph.bank[i]!.entry);
  }
  return "Graph " + graph.turn + " / " + total;
}

export const width = 262144;
export const keep = 3;
const arrays: Uint32Array[] = [];
let sequence = 0;

export function replace() {
  const data = new Uint32Array(width);
  const index = sequence++ % keep;
  data[0] = sequence * 29;
  data[width - 1] = sequence * 101;
  arrays[index] = data;
  return data;
}

export function inspectArrays() {
  let checksum = 0;
  for (let i = 0; i < arrays.length; i++) {
    const data = arrays[i]!;
    checksum += (data[0]! + data[width - 1]!) * (i + 1);
  }
  return "Arrays " + arrays.length + " / " + checksum;
}

export function clearArrays() {
  arrays.length = 0;
  sequence = 0;
}
