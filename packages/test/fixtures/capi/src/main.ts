import { createApp, h } from "@skathi-native/runtime";
import { app, appLaunch } from "skathi:app";

createApp({ render: () => h("div", "Hello from Skathi") }).mount("#app");

if (appLaunch.argv.includes("quit")) {
  setTimeout(() => app.quit({ exitCode: appLaunch.argv.includes("привет") ? 42 : 1 }), 50);
}
