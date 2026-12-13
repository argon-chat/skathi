import { createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { twice } from "native:arithmetic";

declare const location: { reload(): void };

interface Counter {
  value: number;
  add(n: number): number;
  close(): void;
}
declare const Counter: new (value: number) => Counter;

interface Shared {
  count: number;
  increment(): void;
}
declare const tools: {
  sum(a: number, b: number): number;
  failure(): never;
  pages(): number;
  number: number;
  invoke(f: (a: number, b: number) => number): number;
  dispatch(f: (value: number) => number): Promise<number>;
  throwingGetter(target: object): number;
  constructor<T>(ctor: new (value: number) => T): T;
  delay(value: number): Promise<number>;
  release(): boolean;
  ready(value: number): Promise<number>;
  later(value: number): Promise<number>;
  immediate(value: number): Promise<number>;
  reject(value: number): Promise<never>;
  throw(value: number): Promise<never>;
  roundtrip(task: Promise<number>): Promise<number>;
  rejection(task: Promise<number>): Promise<boolean>;
  cancelDecode(task: Promise<object>): Promise<never>;
  released(): boolean;
  expose(name: string): void;
  waitForever(task: Promise<number>): Promise<number>;
  collect(): number;
  register(): void;
  temporary(): number;
  bindings(): number;
  native: ArrayBuffer;
  copy: Uint8Array;
  empty: Uint8Array;
  views(view: Uint8Array): number;
  detach(buffer: ArrayBuffer): void;
  import(key: string): Promise<Shared & { latest: Shared }>;
  load(key: string): Promise<unknown>;
  namespace(): Shared;
  unicode(value: string): string;
};

function check(ok: boolean, message: string): void {
  if (!ok) throw new Error(message);
}

function importFromPage(key: string): Promise<unknown> {
  return import(key);
}

function fails(action: () => unknown): boolean {
  try {
    action();
  } catch (error) {
    return error instanceof Error;
  }
  return false;
}

async function test(): Promise<void> {
  const marker = Object as typeof Object & { previous?: () => number };
  if (marker.previous) check(fails(marker.previous), "obsolete callback entered a replacement page");
  if (tools.pages() < 3) marker.previous = tools.pages;
  else delete marker.previous;
  tools.collect();
  const count = tools.bindings();
  for (let i = 0; i < 96; i++) tools.register();
  tools.collect();
  check(tools.temporary() === 42 && tools.bindings() <= count + 8, "managed function cleanup");
  check(tools.sum(20, 22) === twice(21), "typed module and live callback");
  check(
    fails(() => Reflect.apply(tools.sum, tools, [1])),
    "arity",
  );
  check(
    fails(() => Reflect.apply(tools.sum, tools, ["1", 2])),
    "conversion",
  );
  check(fails(tools.failure), "managed exception");
  check(tools.unicode("Я\0😺") === "Я\0😺", "UTF-8");
  check(tools.invoke(tools.sum) === 42, "nested callbacks");
  let getterCalls = 0;
  Object.defineProperties(globalThis, {
    reservedValue: { configurable: true, writable: true, value: undefined },
    reservedGetter: { configurable: true, get: () => ++getterCalls },
  });
  check(
    fails(() => tools.expose("reservedValue")),
    "existing undefined global",
  );
  check(fails(() => tools.expose("reservedGetter")) && getterCalls === 0, "global getter must not run");
  tools.number = 41;
  check((await tools.dispatch((value) => value + 1)) === 42, "retained callback");
  check(
    tools.throwingGetter({
      get bad(): never {
        throw new Error("getter failure");
      },
      good: 42,
    }) === 42,
    "getter recovery",
  );
  check(
    tools.constructor(
      class {
        constructor(public value: number) {}
      },
    ).value === 18,
    "construction",
  );

  const a = new Counter(1);
  const b = new Counter(2);
  check(a instanceof Counter && a.add === b.add && a.add(4) === 5 && b.value === 2, "independent instances");
  b.value = 19;
  check(b.add(23) === 42, "accessor");
  check(fails(() => Reflect.apply(b.add, {}, [1])) && fails(() => new Counter(-1)), "receiver and constructor");
  a.close();
  check(fails(() => a.add(0)) && tools.collect() === (tools.pages() - 1) * 2 + 1, "explicit close");

  const bytes = new Uint8Array(tools.native);
  check(bytes[2] === 17 && tools.copy[2] === 7 && tools.views(tools.empty) === 0, "external and copied bytes");
  bytes[3] = 20;
  const view = bytes.subarray(2, 5);
  check(tools.views(view) === 42 && bytes[4] === 42, "view slice and native write");
  const resizable = new ArrayBuffer(8, { maxByteLength: 16 });
  const tracking = new Uint8Array(resizable, 2);
  resizable.resize(1);
  check(tools.views(tracking) === 0, "length-tracking view after shrink");
  resizable.resize(5);
  tracking.set([17, 20]);
  check(tools.views(tracking) === 42 && tracking[2] === 42, "length-tracking view after regrowth");
  tools.detach(tools.native);
  check(
    fails(() => tools.views(view)),
    "detachment",
  );

  const first = tools.delay(1);
  check((await tools.delay(2)) === 2 && tools.release() && (await first) === 1, "out-of-order async handlers");
  check((await tools.ready(41)) === 42, "immediate Task");
  check((await tools.immediate(41)) === 42 && (await tools.later(41)) === 42, "ValueTask delivery");
  check((await tools.roundtrip(Promise.resolve(42))) === 42, "promise round trip");
  check(await tools.rejection(Promise.reject(new Error("page rejection"))), "JS rejection stack");
  check(
    await tools.cancelDecode(Promise.resolve({})).then(
      () => false,
      () => tools.released(),
    ),
    "canceled decoder leaked a retained reference",
  );
  for (const reject of [tools.reject, tools.throw]) {
    check(
      await reject(0).then(
        () => false,
        (error: unknown) => String(error).includes("managed fault"),
      ),
      "fault",
    );
  }
  const shared = await importFromPage("managed:shared");
  check(shared === tools.namespace(), "dynamic page import");
  check(
    await importFromPage("managed:unknown").then(
      () => false,
      () => true,
    ),
    "unregistered page import",
  );
  const entry = await tools.import("managed:entry");
  await tools.load("managed:old");
  check((await tools.import("managed:old")).count === 42, "module replacement");
  check((await tools.import("managed:forbidden")).count === 42, "managed loader policy");
  check(entry.latest === tools.namespace(), "module namespace identity");
  entry.increment();
  check(entry.count === 41 && tools.namespace().count === 41, "live exports");
  for (const key of ["managed:throws", "managed:missing"]) {
    check(
      await tools.import(key).then(
        () => false,
        () => true,
      ),
      "module rejection",
    );
  }
  check(b.value === 42, "instance survived async work");
  void tools.waitForever(new Promise(() => {}));
}

createApp({ render: () => h("div", "Managed JavaScript") }).mount("#app");
test().then(
  () => {
    if (tools.pages() < 3) location.reload();
    else app.quit({ exitCode: 42 });
  },
  (error: unknown) => {
    console.error(error);
    app.quit({ exitCode: 1 });
  },
);
