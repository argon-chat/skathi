async function churn(kind, count) {
  const url = URL.createObjectURL(new Blob(["postMessage(42)"], { type: "text/javascript" }));
  try {
    for (let n = 0; n < count; n++) {
      if (kind === "worker") {
        const w = new Worker(url);
        try {
          await new Promise((ok, fail) => {
            w.onmessage = ok;
            w.onerror = fail;
          });
        } finally {
          w.terminate();
        }
      } else {
        const i = await isolator.create({ level: "vm", expose: { probe: { call: (callback) => callback(42) } } });
        try {
          i.define("probe", "import {call} from 'host:probe'; export const check = () => call(x => x)");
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
