import { until } from "./_edited-app";

export function echoServer() {
  let idle: ((response: Response) => void) | undefined;
  let token = "";
  let awake = false;
  let cancelled = 0;
  let pending = 0;
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request, server) {
      if (server.upgrade(request)) return;
      const url = new URL(request.url);
      switch (url.pathname) {
        case "/idle":
          return new Promise<Response>((resolve) => {
            idle = resolve;
          });
        case "/awake":
          awake = !!token && url.searchParams.get("token") === token;
          return new Response(null, { status: awake ? 204 : 400 });
        case "/stalled":
          return new Response(
            new ReadableStream({
              start: (c) => c.enqueue(Uint8Array.of(65)),
              cancel() {
                cancelled++;
              },
            }),
          );
        case "/pending":
          server.timeout(request, 0);
          pending++;
          await new Promise<void>((resolve) => request.signal.addEventListener("abort", () => resolve()));
          pending--;
          return new Response(null);
        case "/echo":
          if (request.method === "POST")
            return new Response("echo " + (await request.text()), { status: 201, headers: { "X-Check": "ok" } });
          break;
        case "/xhr":
          return new Response("local");
        case "/algorithm":
          return new Response("unsupported");
      }
      return new Response(null, { status: 404 });
    },
    websocket: {
      message(socket, data) {
        socket.send("reply " + data);
      },
    },
  });
  return {
    server,
    async expectAbort() {
      await until("the client to cancel the response body", async () => cancelled > 0);
      cancelled--;
    },
    async wake() {
      const reply = await until("a request from the window", async () => idle);
      idle = undefined;
      // No devtools commands between the click and the callback. A query could wake the window.
      await Bun.sleep(300);
      awake = false;
      token = crypto.randomUUID();
      reply(new Response(token));
      await until("the idle window to echo the response", async () => awake);
    },
    async waitForPending(count: number) {
      await until(count + " pending HTTP requests", async () => pending === count);
    },
  };
}
