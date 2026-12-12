import { createApp, h, ref } from "@skathi-native/runtime";
import { app, appLaunch } from "skathi:app";
import { fs } from "skathi:fs";
import { NativeBuffer } from "skathi:memory";
import {
  acrossReload,
  checkReload,
  copy,
  create,
  edit,
  editLater,
  expired,
  fileName,
  on,
  page,
  place,
  send,
} from "native:buffers";

declare const location: { reload(): void };

const width = ref(48);
let ready = false;
createApp({
  render: () =>
    h("div", { style: "position:absolute;inset:0" }, [
      h("sk-surface", {
        name: "video",
        style: "position:absolute;width:60px;height:60px",
        onSurfaceready: () => (ready = true),
      }),
      width.value > 0
        ? h("sk-layer", {
            name: "selection",
            style: `position:absolute;left:100px;width:${width.value}px;height:40px`,
          })
        : null,
    ]),
}).mount("#app");

function check(ok: boolean, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

async function test(): Promise<void> {
  const generation = page();
  if (generation === 1) {
    await place(width.value);
    const loan = NativeBuffer.alloc(64);
    const view = new Uint8Array(loan.buffer);
    void acrossReload(loan);
    check(view.byteLength === 0, "missing loan before reload");
    location.reload();
    return;
  }
  check(generation === 2, "unexpected reload count");
  await checkReload();
  const ordinary = new Uint8Array([5, 6, 7]);
  check(copy(ordinary.subarray(1))[0] === 7 && ordinary[1] === 6, "ordinary bytes must be copied");
  for (const size of [0, 1 << 20]) {
    const bytes = create(size);
    check(bytes.byteLength === size && expired(), "transferred ownership");
    if (size) check(new Uint8Array(bytes.buffer)[size - 1] === 71, "buffer content");
    check(edit(bytes) === size && expired(), "sync loan");
    if (size) check(new Uint8Array(bytes.buffer)[0] === 23, "sync mutation");
    bytes.free();
    bytes.free();
  }

  const bytes = NativeBuffer.alloc(32);
  for (const outcome of [0, 1, 2]) {
    const original = new Uint8Array(bytes.buffer);
    const task = editLater(bytes, outcome);
    check(original.byteLength === 0, "task must detach JS storage");
    let failed = false;
    try {
      await task;
    } catch (error) {
      failed = error instanceof Error;
    }
    check(failed === (outcome !== 0), "unexpected task outcome");
    check(new Uint8Array(bytes.buffer)[0] === outcome + 1 && expired(), "task did not return its loan");
  }
  bytes.free();

  const path = appLaunch.argv.at(-1);
  check(!!path && fileName(await fs.file(path)) === "app.skpk", "disk-backed File");
  for (const imitation of [{ path }, new File([], "made-up")]) {
    let rejected = false;
    try {
      Reflect.apply(fileName, undefined, [imitation]);
    } catch (error) {
      rejected = error instanceof Error;
    }
    check(rejected, "untrusted file path");
  }
  const transfer = new Promise<NativeBuffer>((resolve) => {
    const off = on("bytes", (value) => {
      off();
      resolve(value);
    });
  });
  await send();
  const event = await transfer;
  check(event.byteLength === 64 && new Uint8Array(event.buffer)[63] === 71, "event transfer");
  event.free();

  await place(width.value);
  width.value = 96;
  await place(width.value);
  width.value = 0;
  await place(0);
  check(ready, "surface did not receive a frame");
  app.quit({ exitCode: 42 });
}

void test().catch((error: unknown) => {
  console.error(error);
  app.quit({ exitCode: 1 });
});
