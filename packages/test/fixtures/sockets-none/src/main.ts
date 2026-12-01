import { createApp, h } from "@skathi-native/runtime";
import { TcpSocket, type SocketError } from "skathi:network";

const state: { result: string | null } = { result: null };

Object.assign(globalThis, {
  __SK_TEST_SOCKETS_NONE__: {
    get result() {
      return state.result;
    },
    connect(port: number) {
      TcpSocket.connect({ host: "127.0.0.1", port }).then(
        (s) => {
          state.result = "connected";
          void s.close();
        },
        (e: unknown) => (state.result = (e as SocketError).code ?? String(e)),
      );
    },
  },
});

createApp({ render: () => h("div", { id: "ready" }, "sockets-none") }).mount();
