import { createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { isolator } from "skathi:isolator";
import { echo, fail, identity, immediate, invalid, later, on, pending, unsuccessful } from "native:contract";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

function thrown(run: () => unknown): unknown {
  try {
    run();
  } catch (error) {
    return error;
  }
  throw new Error("expected an exception");
}

const events = new Promise<void>((resolve, reject) => {
  let ticks = 0;
  const unsubscribe = on("tick", (bytes) => {
    ticks++;
    if (!(bytes instanceof Uint8Array) || bytes[1] !== 42) reject(new Error("event data"));
    unsubscribe();
  });
  on("done", () => (ticks === 1 ? resolve() : reject(new Error("unsubscribe"))));
});

createApp({ render: () => h("div", "C modules") }).mount("#app");

async function rejected(promise: Promise<unknown>): Promise<Error> {
  try {
    await promise;
  } catch (error) {
    if (error instanceof Error) return error;
    throw error;
  }
  throw new Error("expected promise rejection");
}

async function tasks(): Promise<void> {
  const order: number[] = [];
  const first = later(0).catch((error: unknown) => {
    order.push(0);
    throw error;
  });
  const second = later(1).then((value) => {
    order.push(1);
    return value;
  });
  void pending();
  const [failure, bytes] = await Promise.all([rejected(first), second]);
  check(order.join() === "1,0" && bytes instanceof Uint8Array && bytes[1] === 42, "task order and byte copy");
  check(
    failure.message === "ошибка\0native" &&
      "data" in failure &&
      failure.data instanceof Uint8Array &&
      failure.data[1] === 42,
    "task error",
  );
  const result = immediate({ n: 42 });
  check(immediate.length === 1 && result instanceof Promise && (await result).n === 42, "immediate task");
  check((await immediate(undefined)) === undefined, "missing task result");
  check((await rejected(unsuccessful())).message.includes("start"), "failed handoff");
  check((await rejected(unsuccessful(null))).name === "AbortError", "cancelled task");
  check((await rejected(unsuccessful(true))) instanceof TypeError, "invalid task result");
  check((await rejected(immediate(1n))) instanceof TypeError, "invalid task argument");
}

async function test(): Promise<void> {
  check(echo.length === 1 && echo() === undefined && echo(undefined) === undefined && echo(null) === null, "arity");
  check(identity().app && identity().id === 0, "page caller");
  const source = new Uint8Array([99, 2, 3, 99]);
  const value = echo({
    "音\0я": "Привет\0🌍",
    children: [{ enabled: true, count: 3.25, empty: [], bytes: source.subarray(1, 3) }],
    absent: undefined,
    list: [undefined, null, false],
  });
  const child = value.children[0]!;
  check(value["音\0я"] === "Привет\0🌍" && child.enabled && child.count === 3.25, "UTF-8 record");
  check(
    !Object.hasOwn(value, "absent") && value.list[0] === null && value.list[1] === null && value.list[2] === false,
    "missing",
  );
  check(Array.isArray(child.empty) && !child.empty.length, "empty array");
  check(child.bytes instanceof Uint8Array && child.bytes.length === 2 && child.bytes[1] === 3, "view bounds");
  check(echo(source.buffer) instanceof Uint8Array && echo(new Uint8Array()).length === 0, "buffers");
  check(echo(Number.MAX_SAFE_INTEGER) === Number.MAX_SAFE_INTEGER, "integer precision");
  for (const invoke of [invalid, () => echo(2 ** 53), () => echo({ nested: NaN }), () => echo(1n)]) {
    const error = thrown(invoke);
    check(error instanceof TypeError && error.message.includes("native:contract."), "invalid number");
  }
  const sentinel = new Error("getter");
  const original = thrown(() =>
    echo({
      get field(): never {
        throw sentinel;
      },
    }),
  );
  check(original === sentinel, "JS exception identity");
  const failure = thrown(() => fail({ code: 17, bytes: source }));
  check(failure instanceof Error && failure.message === "ошибка\0native", "error message");
  const data = (failure as { data: { code: number; bytes: Uint8Array } }).data;
  check(data.code === 17 && data.bytes instanceof Uint8Array, "error data");

  const allowed = await isolator.create({ level: "vm", name: "гость", modules: ["native:contract"] });
  allowed.define(
    "probe",
    `import { identity, immediate, pending } from "native:contract";
    export async function caller() {
      void pending();
      return immediate(await identity());
    }`,
  );
  const probe = await allowed.import("probe");
  const caller = (await probe.call("caller")) as ReturnType<typeof identity>;
  check(!caller.app && caller.id === allowed.id && caller.name === "гость", "isolate caller");
  await allowed.terminate();
  check(isolator.supports("process").available, "C embedder did not enable helper routing");
  const helper = await isolator.create({ level: "process", name: "child", modules: ["native:contract"] });
  helper.define(
    "probe",
    `import { identity, immediate } from "native:contract";
    export async function inspect() { return immediate(await identity()); }`,
  );
  const module = await helper.import("probe");
  const remote = (await module.call("inspect")) as ReturnType<typeof identity>;
  check(!remote.app && remote.id === helper.id && remote.name === "child", "process isolate caller");
  await helper.terminate();
  for (const level of ["vm", "process"] as const) {
    const denied = await isolator.create({ level, modules: [] });
    const refused = await denied.import("native:contract").then(
      () => false,
      () => true,
    );
    await denied.terminate();
    check(refused, `${level} isolate imported an ungranted module`);
  }
}

Promise.all([tasks(), test(), events]).then(
  () => app.quit({ exitCode: 42 }),
  (error: unknown) => {
    console.error(error);
    app.quit({ exitCode: 1 });
  },
);
