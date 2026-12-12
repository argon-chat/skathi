import { createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { isolator } from "skathi:isolator";
import { echo, fail, identity, invalid, on } from "native:contract";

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
  allowed.define("probe", 'import { identity } from "native:contract"; export const caller = () => identity();');
  const probe = await allowed.import("probe");
  const caller = (await probe.call("caller")) as ReturnType<typeof identity>;
  check(!caller.app && caller.id === allowed.id && caller.name === "гость", "isolate caller");
  await allowed.terminate();
  const denied = await isolator.create({ level: "vm", modules: [] });
  const refused = await denied.import("native:contract").then(
    () => false,
    () => true,
  );
  await denied.terminate();
  check(refused, "isolate imported an ungranted module");
}

Promise.all([test(), events]).then(
  () => app.quit({ exitCode: 42 }),
  (error: unknown) => {
    console.error(error);
    app.quit({ exitCode: 1 });
  },
);
