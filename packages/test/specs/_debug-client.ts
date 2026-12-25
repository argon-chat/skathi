import { connect, type Socket } from "node:net";
import { createInterface } from "node:readline";
import type { SkApp } from "../src/index";
import { readHandshake } from "../src/wire";
import { until } from "./_edited-app";

export type Reply = {
  ok: boolean;
  data?: any;
  error?: string;
  paused?: number;
  pending?: boolean;
  unavailable?: boolean;
};

/** One connection to the devtools, which answers by `id` and collects the events. */
export class Client {
  readonly events: any[] = [];
  #socket: Socket;
  #waiting = new Map<number, (reply: Reply) => void>();
  #last = 0;
  constructor(target: Pick<SkApp, "slotDir">) {
    const { port, token } = readHandshake(target.slotDir);
    this.token = token;
    this.#socket = connect({ host: "127.0.0.1", port });
    this.#socket.on("error", () => {});
    const lines = createInterface({ input: this.#socket });
    // An app that ends resets the connection.
    lines.on("error", () => {});
    lines.on("line", (line) => {
      const message = JSON.parse(line);
      if (message.event) this.events.push(message);
      else this.#waiting.get(message.id)?.(message);
    });
  }
  private token: string;
  ask(cmd: string, args: Record<string, unknown> = {}): Promise<Reply> {
    const id = ++this.#last;
    const reply = new Promise<Reply>((resolve) => this.#waiting.set(id, resolve));
    this.#socket.write(`${JSON.stringify({ token: this.token, id, cmd, ...args })}\n`);
    return reply;
  }
  async debug(op: string, args: Record<string, unknown> = {}): Promise<any> {
    const reply = await this.ask("debug", { op, ...args });
    if (!reply.ok) throw new Error(`${op}: ${reply.error}`);
    return reply.data;
  }
  /** The next pause, or the one there is. */
  async pause(): Promise<any> {
    const { paused } = await this.debug("wait", { timeoutMs: 5000 });
    if (!paused) throw new Error("the app did not pause");
    return paused;
  }
  async event(type: string): Promise<any> {
    return until(`the event ${type}`, async () => this.events.find((e) => e.type === type));
  }
  close(): void {
    this.#socket.destroy();
  }
}
