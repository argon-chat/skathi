interface Payload {
  text: string;
  query: URLSearchParams;
  encoded: Uint8Array;
}

interface Box {
  title: string;
  leaf: Readonly<ReturnType<typeof literal>>;
  child: { slots: number[]; item: Payload | null; parent: Box | null };
  alias: Uint8Array | null;
}

let owner: Box | null = null;
const weak: WeakRef<object>[] = [];
let revision = 0;

function data(): Box {
  let view: Uint8Array | null = null;
  return {
    title: "AЯ🌍",
    leaf: Object.freeze(literal()),
    child: { slots: [3, 7], item: null, parent: null },
    get alias() {
      return view;
    },
    set alias(value) {
      view = value;
    },
  };
}

function literal() {
  return { code: 17, text: "same" };
}

function rejectsWrite(box: Box) {
  try {
    box.title = "changed";
    return false;
  } catch {
    return true;
  }
}

export function freeze() {
  const first = literal();
  const second = literal();
  first.code++;
  if (first === second || second.code !== 17 || first.text !== second.text) throw "Object literal lost its identity";
  const box = data();
  const other = data();
  if (box === other || box.child === other.child || box.child.slots === other.child.slots) throw "Shared data literal";
  if (box.leaf === other.leaf || !Object.isFrozen(box.leaf)) throw "Shared frozen literal";
  if (Object.freeze(box) !== box || !Object.isFrozen(box) || Object.isFrozen(box.child))
    throw "Expected a shallow freeze";
  if (!rejectsWrite(box) || box.title !== "AЯ🌍") throw "Frozen property changed";
  box.child.slots[0] = 51;
  box.child.parent = box;
  if (Object.isFrozen(other) || other.child.slots[0] !== 3 || other.child.parent !== null)
    throw "Mutation crossed data literals";
  owner = box;
  weak.length = 0;
  weak.push(new WeakRef(box), new WeakRef(box.child), new WeakRef(box.leaf));
  return "Frozen " + box.title;
}

export function update() {
  const text = "Мир + & 🚀 " + ++revision;
  const query = new URLSearchParams("empty=");
  query.set("tag", "AЯ🌍");
  query.set("text", text);
  const encoded = new TextEncoder().encode(text);
  const item = Object.freeze({ text, query, encoded });
  owner!.child.item = item;
  owner!.alias = new Uint8Array(encoded.buffer, encoded.byteOffset + 1, encoded.length - 1);
  weak[3] = new WeakRef(item);
  weak[4] = new WeakRef(owner!.alias);
  weak[5] = new WeakRef(encoded.buffer);
  return "Stored " + revision;
}

export function verify() {
  const box = owner!;
  const item = box.child.item!;
  if (weak[0]!.deref() !== box || weak[1]!.deref() !== box.child || weak[3]!.deref() !== item)
    throw "Lost object identity";
  if (weak[2]!.deref() !== box.leaf || box.leaf.code !== 17 || box.leaf.text !== "same") throw "Lost frozen literal";
  if (!Object.isFrozen(box) || !Object.isFrozen(item) || box.child.parent !== box) throw "Lost frozen cycle";
  if (box.child.slots[0] !== 51 || box.child.slots[1] !== 7) throw "Lost mutable child";
  const alias = box.alias!;
  if (alias !== weak[4]!.deref() || alias.buffer !== weak[5]!.deref() || alias.buffer !== item.encoded.buffer)
    throw "Lost aliased storage";
  const byte = item.encoded[1]!;
  alias[0] = byte ^ 1;
  if (item.encoded[1] !== (byte ^ 1)) throw "Aliased write missed original";
  alias[0] = byte;
  const tag = item.query.get("tag")!;
  const content = item.query.get("text")!;
  if (typeof box.title !== "string" || box.title !== tag || tag !== "AЯ🌍" || item.query.get("empty") !== "")
    throw "Literal round trip failed";
  const decoder = new TextDecoder();
  const literal = new TextEncoder().encode("AЯ🌍");
  if (decoder.decode(literal) !== tag || decoder.decode(item.encoded) !== content || content !== item.text)
    throw "Text encoding failed";
  return tag.length + " / " + literal.length + " / " + item.encoded.length + " / " + item.query.toString();
}

export function drop() {
  owner = null;
  return "Dropped";
}

export function audit() {
  let live = 0;
  for (let i = 0; i < weak.length; i++) {
    if (weak[i]!.deref() !== undefined) live++;
  }
  return "Remaining " + live + " of " + weak.length;
}
