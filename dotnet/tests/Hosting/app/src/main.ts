import { createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { id } from "native:identity";
import { add, available, binary, count, first, flush, get, matrix, on, save, signal, type User } from "native:users";

function check(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

async function test(): Promise<void> {
  check(available && count() === 3 && id(18) === 18, "module registration");
  check(get.length === 1 && save.length === 1 && add.length === 5, "injected arguments");
  check(add(1, 2, 3, 4) === null && add(1, 2, 3, 4, 5) === 15, "nullable arguments");
  check((await get(0)) === null, "nullable result");
  const user = await get(42);
  check(user?.["display-name"] === "Анна" && user.id === 42, "user");
  check(user.bytes instanceof Uint8Array && binary(user.bytes)[1] === 9, "binary");
  check(user.profile?.tags[1] === null && user.profile.scores?.rank === null, "nullable fields");
  const saved = await save([user, null, { ...user, profile: null }]);
  check(saved[0]?.profile?.scores?.points[1] === 5 && saved[1] === null && saved[2]?.profile === null, "nested arrays");
  check((await save([])).length === 0 && matrix([[null], []])[0]?.[0] === null, "array shape");
  check(first(["ok"]) === "ok", "required items");
  for (const invalid of [[null], null]) {
    let rejected = false;
    try {
      Reflect.apply(first, undefined, [invalid]);
    } catch (error) {
      rejected = error instanceof Error;
    }
    check(rejected, "required argument accepted null");
  }

  const changed = new Promise<User>((resolve) => {
    const off = on("changed", (value) => {
      off();
      resolve(value);
    });
  });
  check(signal(user) === undefined && (await flush()) === undefined, "void results");
  check((await changed).bytes[0] === 7, "typed event");
}

createApp({ render: () => h("div", "Generated bindings") }).mount("#app");
test().then(
  () => app.quit({ exitCode: 42 }),
  (error: unknown) => {
    console.error(error);
    app.quit({ exitCode: 1 });
  },
);
