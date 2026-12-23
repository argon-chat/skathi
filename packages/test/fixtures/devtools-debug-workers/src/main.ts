import { createApp, h } from "vue";
import * as isolation from "skathi:isolator";
import { area } from "./area";

const heard: string[] = [];

function start(name: string): Worker {
  const worker = new Worker(new URL("./area.worker.ts", import.meta.url), { type: "module", name });
  worker.onmessage = (event) => heard.push(String(event.data));
  worker.onerror = (event) => {
    event.preventDefault();
    heard.push(`error ${"message" in event ? event.message : event.type}`);
  };
  return worker;
}

Object.assign(globalThis, { area, heard, start, isolation });
createApp({ render: () => h("p", "Workers") }).mount();
