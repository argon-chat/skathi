import { app, appLaunch } from "skathi:app";
import { os } from "skathi:os";
import { Runtime } from "skathi:runtime";
import SumWorker from "./sum.worker.ts?worker";
import tone from "./tone.worklet.ts?worklet";
import echo from "./echo.worklet.ts?worklet";

let sum = false;
let message = false;
let rendered = false;

function finish() {
  if (sum && message && rendered) app.quit({ exitCode: 42 });
}

async function start() {
  const singleFile = os.platform === "darwin" || appLaunch.argv.includes("--expect-single-file");
  if (!Runtime.isAot() || Runtime.isSingleFile() !== singleFile) throw new Error("Unexpected script image packaging");
  const worker = new SumWorker<{ values: number[] }, { answer: number; name: string }>({ name: "sum" });
  worker.onerror = () => app.quit({ exitCode: 2 });
  worker.onmessage = ({ data }) => {
    sum = data.answer === 42 && data.name === "sum";
    worker.terminate();
    finish();
  };
  worker.postMessage({ values: [17, 25] });
  const context = new AudioContext();
  await context.audioWorklet.addModule(tone);
  await context.audioWorklet.addModule(echo);
  const oscillator = new AudioWorkletNode(context, "tone", { numberOfInputs: 0 });
  oscillator.onprocessorerror = () => app.quit({ exitCode: 3 });
  oscillator.port.onmessage = (event) => {
    rendered = event.data === 128;
    finish();
  };
  oscillator.connect(context.destination);
  const responder = new AudioWorkletNode(context, "echo");
  responder.port.onmessage = (event) => {
    message = event.data === "reply:42";
    finish();
  };
  responder.port.postMessage(42);
}

setTimeout(() => app.quit({ exitCode: 4 }), 10000);
start().catch((error: unknown) => {
  console.error(String(error));
  app.quit({ exitCode: 5 });
});
