<script setup lang="ts">
import { ref } from "vue";
const status = ref("Ready");
const finished = ref(0);
const port = localStorage.getItem("port");
const origin = "http://127.0.0.1:" + port;
function exceptionName(error: unknown) {
  if (!(error instanceof DOMException)) throw error;
  return error.name;
}
async function http() {
  const r = await fetch(origin + "/echo", { method: "POST", body: "probe Ω" });
  const text = await r.text();
  return r.status + " " + r.headers.get("x-check") + " " + text;
}
async function idle() {
  const token = await (await fetch(origin + "/idle")).text();
  const awake = await fetch(origin + "/awake?token=" + encodeURIComponent(token));
  return awake.status + " awake";
}
async function abort() {
  const controller = new AbortController();
  const response = await fetch(origin + "/stalled", { signal: controller.signal });
  if (!response.body) return "Missing body";
  const reader = response.body.getReader();
  const first = await reader.read();
  if (first.done) return "Unexpected end of body";
  const events = [String(first.value[0])];
  controller.signal.addEventListener("abort", (e) => events.push(e.type));
  const next = reader.read().catch((e: unknown) => events.push(exceptionName(e)));
  controller.abort();
  await next;
  return events.join(" ") + " " + response.bodyUsed;
}
async function pending() {
  return (await fetch(origin + "/pending")).text();
}
function quit() {
  setTimeout(() => window.close(), 50);
}
function xhr() {
  return new Promise<string>((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open("GET", origin + "/xhr");
    request.onload = () => resolve(request.status + " " + request.responseText);
    request.onerror = () => reject("xhr error");
    request.send();
  });
}
function ws() {
  return new Promise<string>((resolve, reject) => {
    const socket = new WebSocket("ws://127.0.0.1:" + port + "/socket");
    const messages: string[] = [];
    socket.onopen = () => socket.send("Skathi");
    socket.onmessage = (event) => {
      messages.push(String(event.data));
      socket.close();
    };
    socket.onclose = () => {
      if (socket.readyState !== WebSocket.CLOSED) return reject("socket still open");
      resolve(messages.join(" "));
    };
    socket.onerror = () => reject("socket error");
  });
}
async function invalidSocket() {
  try {
    const socket = new WebSocket("ws://127.0.0.1:" + port + "/socket#fragment");
    socket.close();
    return "accepted";
  } catch (e) {
    return exceptionName(e);
  }
}
async function digest() {
  const bytes = new TextEncoder().encode("Skathi");
  const result = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(result), (b) => b.toString(16).padStart(2, "0")).join("");
}
async function digestRejection() {
  const algorithm = await (await fetch(origin + "/algorithm")).text();
  const events: string[] = [];
  const result = crypto.subtle.digest(algorithm, new Uint8Array()).catch((e: unknown) => events.push(exceptionName(e)));
  events.push("sync");
  await result;
  return events.join(" ");
}
function file() {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (!(reader.result instanceof ArrayBuffer)) return reject(new Error("Missing file buffer"));
      resolve(new TextDecoder().decode(new Uint8Array(reader.result)));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsArrayBuffer(new Blob(["data Ω"]));
  });
}
async function gzip() {
  const zip = new CompressionStream("gzip");
  const unzip = new DecompressionStream("gzip");
  const done = zip.readable.pipeTo(unzip.writable);
  const writer = zip.writable.getWriter();
  const input = new TextEncoder().encode("small payload");
  const write = writer.write(input);
  const closing = writer.close();
  const reader = unzip.readable.getReader();
  let output = "";
  for (let i = 0; i < 16; i++) {
    const part = await reader.read();
    if (part.done) break;
    output += new TextDecoder().decode(part.value);
  }
  await write;
  await closing;
  await done;
  return output;
}
async function cancel() {
  const events: string[] = [];
  const stream = new ReadableStream({
    cancel(reason: unknown) {
      events.push(String(reason));
    },
  });
  const reader = stream.getReader();
  const read = reader.read().then((part) => events.push(part.done ? "done" : "chunk"));
  const stop = reader.cancel("stop").then(() => events.push("cancelled"));
  await Promise.all([read, stop]);
  reader.releaseLock();
  return events.join(" ") + " " + stream.locked;
}
async function run(action: () => Promise<string>) {
  status.value = "Working";
  try {
    status.value = await action();
  } catch (e) {
    status.value = "Error " + String(e);
  }
  finished.value++;
}
</script>
<template>
  <main>
    <span :data-finished="finished">{{ status }}</span>
    <button @click="run(http)">fetch</button>
    <button @click="run(xhr)">XMLHttpRequest</button>
    <button @click="run(ws)">WebSocket</button>
    <button @click="run(digest)">Web Crypto</button>
    <button @click="run(file)">FileReader</button>
    <button @click="run(gzip)">gzip</button>
    <button @click="run(abort)">Fetch abort</button>
    <button @click="run(cancel)">Stream cancel</button>
    <button @click="run(digestRejection)">Digest rejection</button>
    <button @click="run(invalidSocket)">WebSocket rejection</button>
    <button @click="run(idle)">Idle fetch</button>
    <button @click="run(pending)">Pending fetch</button>
    <button class="quit" @click="quit">Close</button>
  </main>
</template>
