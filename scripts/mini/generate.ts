export function generate(seed: number, count: number): string {
  let state = seed >>> 0;
  function draw(limit: number) {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return Math.floor((state / 0x100000000) * limit);
  }
  const index = () => draw(17) - 8;
  const edges = [0, 0x61, 0xff, 0x100, 0x301, 0xd7ff, 0xd800, 0xdbff, 0xdc00, 0xdfff, 0xe000, 0xffff];
  const unit = () => edges[draw(edges.length + 1)] ?? draw(65536);
  const families = [
    () => ["copyWithin", draw(64), index(), index(), index(), draw(6)],
    () => ["unicode", unit(), unit(), unit(), index(), index()],
    () => ["views", draw(6), draw(0x100000000), draw(2), draw(5), draw(5)],
    () => ["coerce", draw(8), draw(8), draw(8), draw(5), draw(4)],
    () => ["map", draw(7), draw(7), draw(7), draw(7), draw(7)],
    () => ["iterator", draw(6), draw(6), draw(2), draw(2), draw(2)],
    () => ["promise", draw(3), draw(3), draw(3)],
  ];
  const inputs = Array.from({ length: count }, (_, i) => families[i % families.length]!());
  // Embed one data string so that larger batches don't produce more native instructions.
  return `
const inputs = JSON.parse(${JSON.stringify(JSON.stringify(inputs))});
const trace = [];
function show(n) { return Object.is(n, -0) ? "-0" : String(n); }
function run(input, log) {
    const op = input[0];
    if (op === "copyWithin") {
        const [, mask, target, from, to, write] = input;
        const array = new Array(6);
        for (let i = 0; i < array.length; i++) if (mask & (1 << i)) array[i] = i;
        const start = {valueOf() { log.push(array.join()); array[write] = 9; return from; }};
        array.copyWithin(target, start, to);
        return Object.keys(array).join() + "/" + array.join();
    }
    if (op === "unicode") {
        const [, a, b, c, start, end] = input;
        const s = String.fromCharCode(a, b, c);
        const slice = s.slice(start, end);
        for (const ch of s) log.push(String(ch.codePointAt(0)));
        const units = [];
        for (let i = 0; i < slice.length; i++) units.push(slice.charCodeAt(i));
        return units.join() + "/" + s.charCodeAt(start) + "/" + s.codePointAt(end);
    }
    if (op === "views") {
        const [, offset, word, little, from, to] = input;
        const bytes = new Uint8Array(8);
        const view = new DataView(bytes.buffer);
        view.setUint32(offset, word, !!little);
        log.push(bytes.join());
        bytes.set(bytes.subarray(from, from + 4), to);
        return bytes.join() + "/" + view.getInt32(offset, !little);
    }
    if (op === "coerce") {
        const [, a, b, c, throwAt, method] = input;
        const values = [0, -0, NaN, Infinity, -Infinity, -0.5, 1.5, 4294967295];
        function box(i) {
            return { [Symbol.toPrimitive](hint) {
                log.push(i + ":" + hint);
                if (log.length === throwAt) throw new RangeError();
                return values[i];
            }};
        }
        if (method === 0) return show(Math.max(box(a), box(b), box(c)));
        if (method === 1) return show(Math.imul(box(a), box(b)) + Math.round(box(c)));
        if (method === 2) return show(box(a) + box(b) * box(c));
        return [box(a), box(b), box(c)].join();
    }
    if (op === "map") {
        const [, a, b, c, remove, insert] = input;
        const keys = [0, -0, NaN, Infinity, -Infinity, 1, -1];
        const m = new Map();
        m.set(keys[a], 1).set(keys[b], 2).set(keys[c], 3);
        for (const [k, v] of m) {
            log.push(show(k) + "=" + v);
            if (log.length === 1) {
                m.delete(keys[remove]);
                m.set(keys[insert], 4);
            }
        }
        return m.size + "/" + Array.from(m.values()).join();
    }
    if (op === "promise") {
        const [, factory, species, method] = input;
        class P extends Promise {}
        class Q extends Promise {}
        if (species) Object.defineProperty(P, Symbol.species, { value: species === 1 ? null : Q });
        const p = factory === 0 ? P.resolve(42) : factory === 1 ? P.all([]) : new P(() => {});
        log.push(p instanceof P, P.resolve(p) === p, Promise.resolve(p) === p);
        const next = method === 0 ? p.then() : method === 1 ? p.catch() : p.finally();
        return next instanceof P ? "P" : next instanceof Q ? "Q" : next.constructor === Promise ? "Promise" : "?";
    }
    const [, failAt, stopAt, failOnClose, failOnVisit, earlyReturn] = input;
    function* source() {
        try {
            for (let i = 0; i < 5; i++) {
                log.push("yield" + i);
                if (i === failAt) throw new SyntaxError();
                yield i;
            }
        } finally {
            log.push("close");
            if (failOnClose) throw new TypeError();
        }
    }
    for (const i of source()) {
        log.push("visit" + i);
        if (i !== stopAt) continue;
        if (failOnVisit) throw new RangeError();
        if (earlyReturn) return "return";
        break;
    }
    return "done";
}
for (const input of inputs) {
    const log = [];
    let result;
    try { result = run(input, log); }
    catch (error) { result = "throw " + (error instanceof Error ? error.name : String(error)); }
    trace.push(input.join(",") + " [" + log.join("|") + "] " + result);
}
globalThis.__sk_aot_probe = JSON.stringify(trace);
`;
}
