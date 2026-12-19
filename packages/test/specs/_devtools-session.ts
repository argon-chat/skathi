import { connect } from "node:net";
import { createInterface } from "node:readline";
import { readHandshake } from "../src/wire";

type Message = {
  id?: number;
  ok?: boolean;
  data?: { proto?: number; entries?: { key: string; value: string }[]; text?: string };
  event?: string;
  error?: string;
  entries?: { text: string; kind: string }[];
  fps?: number;
  nodes?: number;
  phase?: string;
  seq?: number;
  selected?: boolean;
  node?: { id: number };
  changed?: { id: number; props?: Record<string, string> }[];
};

export async function session(
  slot: string,
  run: (
    send: (...requests: Record<string, unknown>[]) => void,
    next: (match: (message: Message) => boolean) => Promise<Message>,
  ) => Promise<void>,
) {
  const { port, token } = readHandshake(slot);
  const socket = connect({ host: "127.0.0.1", port });
  const lines = createInterface({ input: socket });
  const iterator = lines[Symbol.asyncIterator]();
  const saved: Message[] = [];
  const send = (...requests: Record<string, unknown>[]) => {
    socket.write(requests.map((r) => JSON.stringify({ token, ...r }) + "\n").join(""));
  };
  const next = async (match: (message: Message) => boolean) => {
    const index = saved.findIndex(match);
    if (index !== -1) return saved.splice(index, 1)[0]!;
    for (;;) {
      const row = await iterator.next();
      if (row.done) throw new Error("DevTools closed before the expected reply");
      const message: Message = JSON.parse(row.value);
      if (match(message)) return message;
      saved.push(message);
    }
  };
  try {
    await run(send, next);
  } finally {
    lines.close();
    socket.destroy();
  }
}
