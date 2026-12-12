import { createApp, h } from "@skathi-native/runtime";
import { app, appLaunch } from "skathi:app";
import { fs } from "skathi:fs";
import { denied, granted, page, posted } from "native:context";

declare const location: { reload(): void };

createApp({ render: () => h("div", "Host context") }).mount("#app");

async function probe(): Promise<void> {
  if (page() === 1) {
    location.reload();
    return;
  }
  if (page() !== 2 || !appLaunch.argv.includes("context-argument")) throw new Error("host reload or arguments");
  if ((await fs.readText(granted())) !== "allowed") throw new Error("missing read permission");
  const refused = await fs.readText(denied()).then(
    () => false,
    () => true,
  );
  if (!refused) throw new Error("read escaped the granted path");
  while (!posted()) await new Promise<void>((resolve) => setTimeout(resolve, 10));
  app.quit({ exitCode: 42 });
}

void probe().catch((error: unknown) => {
  console.error(error);
  app.quit({ exitCode: 1 });
});
