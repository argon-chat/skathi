import { afterAll, expect, test } from "bun:test";
import { connect } from "node:net";
import { createInterface } from "node:readline";
import { launch } from "../src/index";
import { readHandshake } from "../src/wire";

const app = await launch({ app: "hello", label: "native-protocol", window: [820, 600] });
afterAll(() => app.close());

type Message = {
  id?: number;
  ok?: boolean;
  data?: { proto?: number; entries?: { key: string; value: string }[]; text?: string };
  event?: string;
  phase?: string;
  seq?: number;
  selected?: boolean;
  node?: { id: number };
  changed?: { id: number; props?: Record<string, string> }[];
};

async function session(
  run: (
    send: (...requests: Record<string, unknown>[]) => void,
    next: (match: (message: Message) => boolean) => Promise<Message>,
  ) => Promise<void>,
) {
  const { port, token } = readHandshake(app.slotDir);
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

test("pipelined requests preserve ids and the order of anonymous replies", async () => {
  await session(async (send, next) => {
    send({ cmd: "text", selector: ".mark" }, { id: 18, cmd: "ping" }, { id: 19, cmd: "query" }, { cmd: "ping" });
    expect((await next((m) => m.id === 18)).data?.proto).toBe(2);
    expect((await next((m) => m.id === 19)).ok).toBe(false);
    expect((await next((m) => m.id === undefined)).data?.text).toBe("◆");
    expect((await next((m) => m.id === undefined)).data?.proto).toBe(2);
  });
}, 15000);

test("tree subscription starts with a base and pushes the next attribute change", async () => {
  const node = (await app.query(".mark")).nodes[0]!.id;
  await session(async (send, next) => {
    send({ id: 1, sub: ["tree"], depth: 32 });
    expect((await next((m) => m.id === 1)).ok).toBe(true);
    const base = await next((m) => m.event === "tree");
    await app.eval('document.querySelector(".mark").setAttribute("data-probe","changed")');
    const diff = await next(
      (m) =>
        m.event === "tree-diff" &&
        !!m.changed?.some((row) => row.id === node && row.props?.["data-probe"] === "changed"),
    );
    expect(diff.seq!).toBeGreaterThan(base.seq!);
    expect((await app.send("tree", { node, depth: 0 })).id).toBe(node);
  });
}, 15000);

test("pick sends hover and chosen nodes and keeps status", async () => {
  await session(async (send, next) => {
    send({ id: 1, sub: ["pick"] });
    await next((m) => m.id === 1);
    await app.send("pick", { op: "start" });
    try {
      await app.send("mouse", { kind: "move", selector: ".mark" });
      const hover = await next((m) => m.phase === "hover" && !!m.node);
      await app.send("mouse", { kind: "down", selector: ".mark" });
      await app.send("mouse", { kind: "up", selector: ".mark" });
      const chosen = await next((m) => m.event === "pick" && m.phase === "chosen");
      expect(chosen.node?.id).toBe(hover.node?.id);
      expect(chosen.selected).toBe(true);
      expect((await app.send("pick", { op: "status" })).node.id).toBe(chosen.node?.id);
    } finally {
      await app.send("pick", { op: "stop" });
    }
  });
}, 15000);

test("declaration toggles and inline overrides recascade the selected node", async () => {
  const mark = async () => (await app.query(".mark")).nodes[0]!;
  const before = await mark();
  const node = before.id;
  type Rule = { order: number; declarations: { property: string }[] };
  const rules: Rule[] = (await app.send("rules", { node })).rules;
  const rule = rules.find((r) => r.declarations.some((d) => d.property === "margin-left"))!;
  const index = rule.declarations.findIndex((d) => d.property === "margin-left");
  const toggle = () => app.send("style-toggle", { node, rule: rule.order, index });
  expect((await toggle()).enabled).toBe(false);
  expect((await mark()).bounds!.x).toBeLessThan(before.bounds!.x);
  expect((await toggle()).enabled).toBe(true);
  expect((await mark()).bounds!.x).toBe(before.bounds!.x);
  await app.send("style-set", { node, property: "margin-left", value: "41px" });
  expect((await mark()).bounds!.x).toBeGreaterThan(before.bounds!.x);
}, 15000);

test("console completes $0 and inherited names without reading getters", async () => {
  const node = (await app.query(".mark")).nodes[0]!.id;
  expect((await app.send("eval", { node, js: "$0.__skId" })).value).toBe(node);
  const complete = async (text: string) => (await app.send("complete", { node, text, cursor: text.length })).items;
  expect(await complete("$0.getAttr")).toContain("getAttribute");
  expect(await complete("docum")).toContain("document");
  await app.eval("globalThis.__gets=0; globalThis.__probe=Object.create({get sample(){__gets++;return 1}});0");
  expect(await complete("__probe.sam")).toContain("sample");
  expect(await app.eval("__gets")).toBe(0);
}, 15000);

test("native storage observes the last write even when JS reads throw", async () => {
  await session(async (send, next) => {
    try {
      send(
        {
          id: 21,
          cmd: "eval",
          js: 'localStorage.setItem("native-probe","in-tick");globalThis.__savedGet=Storage.prototype.getItem;Storage.prototype.getItem=()=>{throw Error("JS storage read")};0',
        },
        { id: 22, cmd: "storage", area: "local", op: "list" },
      );
      expect((await next((m) => m.id === 21)).ok).toBe(true);
      expect((await next((m) => m.id === 22)).data?.entries).toContainEqual({ key: "native-probe", value: "in-tick" });
    } finally {
      await app.eval('Storage.prototype.getItem=__savedGet;localStorage.removeItem("native-probe")');
    }
  });
}, 15000);
