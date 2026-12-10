import { createApp, h } from "@skathi-native/runtime";
import * as isolation from "skathi:isolator";
import { NativeBuffer } from "skathi:memory";

Object.assign(globalThis, { __SK_TEST_ISOLATION__: isolation, __SK_TEST_NATIVE_BUFFER__: NativeBuffer });
createApp({ render: () => h("div", { id: "ready" }, "Isolates") }).mount("#app");
