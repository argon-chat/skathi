import { appStorage, createApp, h } from "@skathi-native/runtime";
import { app } from "skathi:app";
import { gc } from "skathi:runtime";
import * as isolation from "skathi:isolator";
import { ImageDecoder, ImageEncoder } from "skathi:image";
import { certificatePins, TcpSocket } from "skathi:network";
import { NativeBuffer } from "skathi:memory";
import { dirs, fs } from "skathi:fs";

const previousBoot: unknown = Reflect.get(globalThis, "__SK_TEST_ISOLATOR_BOOT__");
Object.assign(globalThis, {
  __SK_TEST_ISOLATOR_BOOT__: typeof previousBoot === "number" ? previousBoot + 1 : 1,
  __SK_TEST_PINS__: certificatePins,
  __SK_TEST_GC__: gc,
  __SK_TEST_QUIT__: () => app.quit(),
  __SK_TEST_IMAGE__: ImageDecoder,
  __SK_TEST_ENCODER__: ImageEncoder,
  __SK_TEST_TCP__: TcpSocket,
  __SK_TEST_ISOLATION__: isolation,
  __SK_TEST_STORAGE__: appStorage,
  __SK_TEST_NATIVE_BUFFER__: NativeBuffer,
  __SK_TEST_FILES__: { dirs, fs },
});
createApp({ render: () => h("div", { id: "ready" }, "Isolates") }).mount("#app");
