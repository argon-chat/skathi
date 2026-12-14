async function churn(kind, count) {
  const source =
    kind === "worklet"
      ? "registerProcessor('churn', class extends AudioWorkletProcessor { constructor() { super(); this.port.postMessage(42); } process() { return false; } })"
      : "postMessage(42)";
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  try {
    for (let n = 0; n < count; n++) {
      if (kind === "worklet") {
        const audio = new AudioContext();
        try {
          await audio.audioWorklet.addModule(url);
          const node = new AudioWorkletNode(audio, "churn");
          await new Promise((ok, fail) => {
            node.port.onmessage = ok;
            node.onprocessorerror = fail;
          });
        } finally {
          await audio.close();
        }
      } else if (kind === "worker") {
        const w = new Worker(url);
        try {
          await new Promise((ok, fail) => {
            w.onmessage = ok;
            w.onerror = fail;
          });
        } finally {
          w.terminate();
        }
      } else if (kind === "pool-vm" || kind === "pool-realm") {
        const pool = new SharedPool({ slots: 4, slotSize: 65536 });
        const i = await isolator.create({ level: kind === "pool-vm" ? "vm" : "realm", shared: { p: pool } });
        try {
          i.define(
            "plugin",
            "import p from 'shared:p'; export async function run() { const a = await p.acquire(); new Uint8Array(a.bytes)[0] = 42; a.send(1, 7); const b = await p.acquire(); void p.acquire(); return b.byteLength }",
          );
          await (await i.import("plugin")).call("run");
          const slot = await pool.receive();
          if (new Uint8Array(slot.bytes)[0] !== 42 || slot.tag !== 7) throw Error("Unexpected slot contents");
          slot.release();
        } finally {
          await i.terminate();
          pool.close();
        }
      } else {
        const i = await isolator.create({
          level: kind === "realm" ? "realm" : "vm",
          // A realm's first turn includes opening the partition while other churn tests write to disk.
          ...(kind === "realm" ? { limits: { taskTime: 5000 } } : {}),
          modules: ["skathi:image"],
          ...(globalThis.storageChurn
            ? { partition: "churn", storage: { local: true, session: true, indexedDB: true } }
            : {}),
          expose: { probe: { call: (callback) => callback(42) } },
          net: {
            fetch: ["https://example.test/*"],
            ...(globalThis.storageChurn ? { cache: true } : {}),
            websocket: ["wss://example.test/*"],
          },
        });
        try {
          await i.evaluate(
            "import('skathi:image').then(async m=>{const d=new m.ImageDecoder({type:'image/x-portable-pixmap',data:new TextEncoder().encode('P3 1 1 255 255 0 0')});(await d.decode()).image.close();d.close()})",
          );
          if (globalThis.storageChurn)
            await i.evaluate(
              "localStorage.keyName='test'; sessionStorage.keyName='temp'; indexedDB.databases().then(d=>d.length)",
            );
          i.define(
            "probe",
            "import {call} from 'host:probe'; export const check = () => new Blob(['x']).size && new Response('y') && call(x => x)",
          );
          if ((await (await i.import("probe")).call("check")) !== 42) throw Error("Unexpected callback result");
        } finally {
          await i.terminate();
        }
      }
    }
  } finally {
    URL.revokeObjectURL(url);
  }
}
