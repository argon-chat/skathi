import { createApp, h } from "@skathi-native/runtime";
import { gc } from "skathi:runtime";
import * as isolation from "skathi:isolator";
import { NativeBuffer } from "skathi:memory";

const previousBoot: unknown = Reflect.get(globalThis, "__SK_TEST_ISOLATOR_BOOT__");
Object.assign(globalThis, {
  __SK_TEST_ISOLATOR_BOOT__: typeof previousBoot === "number" ? previousBoot + 1 : 1,
  __SK_TEST_GC__: gc,
  __SK_TEST_ISOLATION__: isolation,
  __SK_TEST_NATIVE_BUFFER__: NativeBuffer,
});
createApp({ render: () => h("div", { id: "ready" }, "Isolates") }).mount("#app");
