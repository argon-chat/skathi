import { createApp, h } from "@skathi-native/runtime";
import { gc } from "skathi:runtime";
import * as isolation from "skathi:isolator";
import { NativeBuffer } from "skathi:memory";
import { dirs, fs } from "skathi:fs";

Object.assign(globalThis, {
  __SK_TEST_GC__: gc,
  __SK_TEST_ISOLATION__: isolation,
  __SK_TEST_NATIVE_BUFFER__: NativeBuffer,
  __SK_TEST_FILES__: { dirs, fs },
});
createApp({ render: () => h("div", { id: "ready" }, "Isolates") }).mount("#app");
