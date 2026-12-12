import { createApp, h } from "@skathi-native/runtime";
import { app, appLaunch } from "skathi:app";
import { isolator } from "skathi:isolator";

createApp({ render: () => h("div", "Hello from Skathi") }).mount("#app");

if (appLaunch.argv.includes("quit")) {
  const unexpected = appLaunch.argv.includes("unrouted") && isolator.supports("process").available;
  setTimeout(() => app.quit({ exitCode: appLaunch.argv.includes("привет") && !unexpected ? 42 : 1 }), 50);
}
