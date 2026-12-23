import { createApp, h } from "@skathi-native/runtime";
import { dlopen } from "skathi:ffi";

declare global {
  var __crash: () => void;
}

globalThis.__crash = () => {
  const crt = dlopen("crt", { strtoul: { args: ["usize", "usize", "i32"], returns: "u32" } });
  // 16 is no string's address.
  setTimeout(() => crt.symbols.strtoul(16, 0, 10), 0);
};

createApp({ render: () => h("div", "alive") }).mount("#app");
