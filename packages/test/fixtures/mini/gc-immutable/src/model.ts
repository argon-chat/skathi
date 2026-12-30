interface Payload {
  text: string;
  query: URLSearchParams;
  encoded: Uint8Array;
}

interface Box {
  title: string;
  child: { slots: number[]; item: Payload | null };
}

let owner: Box | null = null;
const weak: WeakRef<object>[] = [];
let revision = 0;

function data(): Box {
  return { title: "AЯ🌍", child: { slots: [3, 7], item: null } };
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
  if (Object.freeze(box) !== box || !Object.isFrozen(box) || Object.isFrozen(box.child))
    throw "Expected a shallow freeze";
  if (!rejectsWrite(box) || box.title !== "AЯ🌍") throw "Frozen property changed";
  box.child.slots[0] = 51;
  if (Object.isFrozen(other) || other.child.slots[0] !== 3) throw "Mutation crossed data literals";
  owner = box;
  weak.length = 0;
  weak.push(new WeakRef(box), new WeakRef(box.child));
  return "Frozen " + box.title;
}

export function update() {
  const text = "Мир + & 🚀 " + ++revision;
  const query = new URLSearchParams("empty=");
  query.set("tag", "AЯ🌍");
  query.set("text", text);
  const item = { text, query, encoded: new TextEncoder().encode(text) };
  owner!.child.item = item;
  weak[2] = new WeakRef(item);
  return "Stored " + revision;
}

export function verify() {
  const box = owner!;
  const item = box.child.item!;
  if (weak[0]!.deref() !== box || weak[1]!.deref() !== box.child || weak[2]!.deref() !== item)
    throw "Lost object identity";
  if (!Object.isFrozen(box) || box.child.slots[0] !== 51 || box.child.slots[1] !== 7) throw "Lost frozen graph";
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
