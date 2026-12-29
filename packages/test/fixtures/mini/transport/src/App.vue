<script setup lang="ts">
import { ref } from "vue";
const status = ref("Ready");
const port = localStorage.getItem("port");
async function http() {
  const r = await fetch("http://127.0.0.1:" + port + "/echo", { method: "POST", body: "probe Ω" });
  const text = await r.text();
  return r.status + " " + r.headers.get("x-check") + " " + text;
}
function xhr() {
  return new Promise<string>((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open("GET", "http://127.0.0.1:" + port + "/xhr");
    request.onload = () => resolve(request.status + " " + request.responseText);
    request.onerror = () => reject("xhr error");
    request.send();
  });
}
function ws() {
  return new Promise<string>((resolve, reject) => {
    const socket = new WebSocket("ws://127.0.0.1:" + port + "/socket");
    socket.onopen = () => socket.send("Skathi");
    socket.onmessage = (event) => {
      resolve(String(event.data));
      socket.close();
    };
    socket.onerror = () => reject("socket error");
  });
}
async function digest() {
  const bytes = new TextEncoder().encode("Skathi");
  const result = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(result), (b) => b.toString(16).padStart(2, "0")).join("");
}
function file() {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(new TextDecoder().decode(new Uint8Array(reader.result as ArrayBuffer)));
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
async function run(action: () => Promise<string>) {
  status.value = "Working";
  try {
    status.value = await action();
  } catch (e) {
    status.value = "Error " + String(e);
  }
}
</script>
<template>
  <main>
    <span>{{ status }}</span>
    <button @click="run(http)">fetch</button>
    <button @click="run(xhr)">XMLHttpRequest</button>
    <button @click="run(ws)">WebSocket</button>
    <button @click="run(digest)">Web Crypto</button>
    <button @click="run(file)">FileReader</button>
    <button @click="run(gzip)">gzip</button>
  </main>
</template>
