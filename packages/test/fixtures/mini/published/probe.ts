import { app, appLaunch, appStorage } from "skathi:app";
import { Runtime } from "skathi:runtime";
import SumWorker from "./sum.worker.ts?worker";
import tone from "./tone.worklet.ts?worklet";

const revision = 1;

export function probe(name: string, value: number) {
  const args = appLaunch.argv;
  if (args.includes("--reject")) return app.quit({ exitCode: 90 });
  setTimeout(() => app.quit({ exitCode: 91 }), 15000);
  run(name, value).catch((error: unknown) => {
    console.error(String(error));
    app.quit({ exitCode: 92 });
  });
}

async function run(name: string, value: number) {
  const args = appLaunch.argv;
  if (!Runtime.isAot() || Runtime.isSingleFile() !== args.includes("--embedded")) throw Error("layout");
  if (app.getVersion() !== "1.2.3" || value !== 21) throw Error("metadata or mount");
  const asset = await fetch("assets/token.txt");
  if (!asset.ok || (await asset.text()) !== name) throw Error("asset");

  const folder = appStorage.folder;
  if (folder !== appStorage.getUserFolder("LOCALAPPDATA", "skathi-mini-" + name + "/storage"))
    throw Error("storage identity: " + folder);
  const key = args[args.length - 1]!;
  const previous = localStorage.getItem(key);
  const token = name + ":" + folder;
  if (previous !== (args.includes("--read") ? token : null)) throw Error("storage contents");

  const worker = new SumWorker<{ values: number[] }, { answer: number; name: string }>({ name });
  const result = new Promise<number>((resolve, reject) => {
    worker.onerror = () => reject(Error("worker"));
    worker.onmessage = ({ data }) => resolve(data.name === name ? data.answer : -1);
  });
  worker.postMessage({ values: [value, value] });
  if ((await result) !== 42) throw Error("sum");
  worker.terminate();

  const context = new AudioContext();
  await context.audioWorklet.addModule(tone);
  const node = new AudioWorkletNode(context, "tone", { numberOfInputs: 0 });
  const rendered = new Promise<boolean>((resolve, reject) => {
    node.onprocessorerror = () => reject(Error("worklet"));
    node.port.onmessage = (event) => resolve(event.data === 128);
  });
  node.connect(context.destination);
  if (!(await rendered)) throw Error("render");
  if (args.includes("--read")) localStorage.removeItem(key);
  else localStorage.setItem(key, token);
  if (!appStorage.flush()) throw Error("flush");
  app.quit({ exitCode: 40 + revision });
}
