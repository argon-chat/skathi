import { createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { isolator } from "skathi:isolator";
import {
  caller,
  callerId,
  cancelled,
  count,
  cycle,
  fail,
  get,
  hold,
  immediate,
  name,
  on,
  scope,
  sum,
  update,
} from "native:users";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

async function rejects(task: Promise<unknown>, reason: string): Promise<void> {
  try {
    await task;
  } catch (error) {
    if (error instanceof Error && (error.message === reason || error.name === reason)) return;
    throw error;
  }
  throw new Error("expected rejection: " + reason);
}

const events = new Promise<void>((resolve, reject) => {
  let total = 0;
  const off = on("changed", (user) => {
    if (user.id !== 23 || user.name !== "event" || !(user.bytes instanceof Uint8Array) || user.bytes[0] !== 98)
      reject(new Error("typed event"));
    total++;
    off();
  });
  on("done", (expected) => (total === expected ? resolve() : reject(new Error("unsubscribe"))));
});

async function test(): Promise<void> {
  check(
    get.length === 1 && update.length === 1 && !hold.length && !caller.length && !scope.length,
    "injected arguments",
  );
  check(caller() === "page" && callerId() === 0 && scope() !== scope() && sum(20, 22) === 42, "caller and scopes");
  void hold();
  const user = await get(42);
  check(user.id === 42 && user.name === "Анна\0🌍" && count() === 3, "managed get and count");
  let threw = false;
  try {
    fail(user.name);
  } catch (error) {
    threw = error instanceof Error && error.message === user.name;
  }
  check(threw, "synchronous exception");
  for (const invalid of [cycle, () => sum(1.5, 2), () => sum(2 ** 32, 0)]) {
    let caught = false;
    try {
      invalid();
    } catch (error) {
      caught = error instanceof Error;
    }
    check(caught, "invalid managed value");
  }
  const source = new Uint8Array(4096);
  source[4095] = 77;
  const pending = update({ ...user, bytes: source });
  source[4095] = 0;
  const changed = await pending;
  check(changed.id === 43 && changed.name === user.name && changed.bytes[4095] === 77, "owned record data");
  check((await name()) === "page" && (await immediate(17)) === 17, "task results");
  await rejects(get(-1), "get failed");
  await rejects(get(0), "AbortError");
  await rejects(update({ ...user, id: -1 }), "update failed");
  await rejects(update({ ...user, id: 0 }), "AbortError");
  for (const level of ["process", "vm"] as const) {
    const guest = await isolator.create({ level, name: "гость", modules: ["native:users"] });
    guest.define(
      "probe",
      `import { caller, callerId, hold, name } from "native:users";
    export async function inspect() {
      void hold();
      return [await caller(), await name(), await callerId()].join("/");
    }`,
    );
    const probe = await guest.import("probe");
    check((await probe.call("inspect")) === `гость/гость/${guest.id}`, `${level} isolate identity`);
    await guest.terminate();
    check(await cancelled(), `terminating a ${level} isolate cancelled the page`);
  }
}

createApp({ render: () => h("div", "Managed modules") }).mount("#app");
Promise.all([test(), events]).then(
  () => app.quit({ exitCode: 42 }),
  (error: unknown) => {
    console.error(error);
    app.quit({ exitCode: 1 });
  },
);
