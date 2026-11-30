import { createApp, h } from "@skathi-native/runtime";
import { serial, type SerialError } from "skathi:serial";

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as SerialError).code ?? (e as Error).name;
  }
};

async function run(path: string) {
  const listed = await serial.list();
  const opened = await code(async () => (await serial.open(path, { baudRate: 115200 })).close());
  const byInfo = await code(async () => listed[0] && (await serial.open(listed[0], { baudRate: 115200 })).close());
  return { listed: listed.map((p) => p.usb?.serialNumber ?? p.path), opened, byInfo };
}

const state: { result: string | null } = { result: null };

Object.assign(globalThis, {
  __SK_TEST_SERIAL_USB__: {
    get result() {
      return state.result;
    },
    start(path: string) {
      run(path).then(
        (result) => (state.result = JSON.stringify({ result })),
        (e: unknown) => (state.result = JSON.stringify({ failed: String(e), code: (e as SerialError).code })),
      );
    },
  },
});

createApp({ render: () => h("div", { id: "ready" }, "serial by USB id") }).mount();
