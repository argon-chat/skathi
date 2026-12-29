<script setup lang="ts">
import { ref } from "vue";

function url() {
  const u = new URL("../pack?z=7", "https://DEMO.test:443/a/b/");
  const params = u.searchParams;
  params.append("name", "a b");
  params.sort();
  const saved = u.href;
  u.search = "?q=last";
  return saved + " " + params.get("q");
}

function params() {
  const p = new URLSearchParams("tag=a&tag=b&tag=c");
  const values = p.getAll("tag");
  p.set("tag", "x");
  p.append("pin", "&");
  return values.join("") + " " + p.size + " " + p.toString();
}

function pattern() {
  const route = new URLPattern({ pathname: "/books/:id" });
  const result = route.exec("https://demo.test/books/42");
  return result!.pathname.groups.id + " " + route.test("https://demo.test/book/42");
}

function headers() {
  const h = new Headers({ "X-Mode": "  A ", "X-Drop": "now" });
  h.append("x-mode", "B");
  h.delete("x-drop");
  h.set("X-Count", "2");
  const items: string[] = [];
  h.forEach((value, key) => items.push(key + "=" + value));
  return items.join(" / ") + " " + h.has("X-Drop");
}

function invalid() {
  try {
    const h = new Headers();
    h.set("bad name", "bad");
    return "accepted";
  } catch (e) {
    return (e as Error).name;
  }
}

function codec() {
  const bytes = new TextEncoder().encode("AЯ🌍");
  bytes[0] = 90;
  return bytes.length + " " + bytes[1] + " " + new TextDecoder().decode(bytes);
}

function into() {
  const out = new Uint8Array(4);
  const count = new TextEncoder().encodeInto("AЯ🌍", out);
  return count.read + " " + count.written + " " + out[2] + " " + out[3];
}

function base64() {
  const data = btoa("ÿA");
  return data + " " + atob(data);
}

async function blob() {
  const b = new Blob(["a", "Ω", "z"], { type: "Text/Plain" });
  const text = await b.slice(1, -1).text();
  return b.size + " " + b.type + " " + text;
}

async function file() {
  const f = new File(["sk"], "beat.txt", { lastModified: 125 });
  const text = await f.text();
  return f.name + " " + f.lastModified + " " + (f instanceof Blob) + " " + text;
}

function form() {
  const form = new FormData();
  form.append("color", "red");
  form.append("color", "blue");
  const all = form.getAll("color");
  form.set("color", "green");
  form.append("extra", "one");
  form.delete("extra");
  return all.join("/") + " " + form.get("color") + " " + form.has("extra");
}

async function request() {
  const req = new Request("https://demo.test/studio", {
    method: "post",
    body: "line",
    headers: { "X-Take": "2" },
  });
  const copy = req.clone();
  const text = await req.text();
  return req.method + " " + req.headers.get("x-take") + " " + req.bodyUsed + " " + copy.bodyUsed + " " + text;
}

async function response() {
  const r = new Response('{"beat":12}', { status: 201, headers: { "X-Ok": "yes" } });
  const value = (await r.json()) as { beat: number };
  return r.status + " " + r.ok + " " + r.headers.get("x-ok") + " " + value.beat + " " + r.bodyUsed;
}

async function dataFetch() {
  const r = await fetch("data:text/plain;base64,U2thdGhp");
  const text = await r.text();
  return r.status + " " + text;
}

async function localFetch() {
  const outside = await fetch("beside-exe.txt");
  const manifest = await fetch("sk/app.native.json");
  const image = await fetch("sk/app.image");
  return outside.status + " " + manifest.status + " " + image.status;
}

async function blobFetch() {
  const source = new Blob(["step"], { type: "text/plain" });
  const src = URL.createObjectURL(source);
  const r = await fetch(src);
  URL.revokeObjectURL(src);
  const text = await r.text();
  try {
    await fetch(src);
    return "accepted after revoke";
  } catch {
    return r.status + " " + text + " revoked";
  }
}

function events() {
  const target = new EventTarget();
  const calls: string[] = [];
  target.addEventListener(
    "tap",
    (event) => {
      calls.push((event as CustomEvent<string>).detail);
      event.preventDefault();
    },
    { once: true },
  );
  const first = target.dispatchEvent(new CustomEvent("tap", { cancelable: true, detail: "hit" }));
  const second = target.dispatchEvent(new Event("tap"));
  return calls.join("/") + " " + first + " " + second;
}

function abort() {
  const controller = new AbortController();
  const signal = controller.signal;
  const calls: string[] = [];
  signal.addEventListener("abort", (e) => calls.push(e.type));
  controller.abort("stopped");
  controller.abort("twice");
  try {
    signal.throwIfAborted();
    return "did not throw";
  } catch (e) {
    return calls.join("/") + " " + signal.aborted + " " + signal.reason + " " + e;
  }
}

function exception() {
  const error = new DOMException("cancelled", "AbortError");
  return error.name + " " + error.code + " " + error.message;
}

function geometry() {
  const p = new DOMPoint(1, 8);
  p.y = 4;
  const m = new DOMMatrix();
  const transformed = m.translateSelf(10, -2).scaleSelf(2).transformPoint(p);
  const r = new DOMRect(8, 2, -3, 5);
  return transformed.x + " " + transformed.y + " " + r.left + " " + r.bottom;
}

function clock() {
  const start = performance.now();
  const t = performance.toJSON();
  return String(
    start >= 0 && performance.now() >= start && t.timeOrigin > 0 && t.timeOrigin === performance.timeOrigin,
  );
}

async function stream() {
  const stream = new ReadableStream<string>({
    start: (controller) => {
      controller.enqueue("a");
      controller.enqueue("b");
      controller.close();
    },
  });
  const reader = stream.getReader();
  const a = await reader.read();
  const b = await reader.read();
  const end = await reader.read();
  reader.releaseLock();
  return a.value + "/" + b.value + " " + end.done + " " + stream.locked;
}

function clone() {
  const part = { id: 8 };
  const src = { list: [part, part] };
  const copy = structuredClone(src);
  copy.list[0]!.id = 42;
  return src.list[0]!.id + " " + copy.list[1]!.id + " " + (copy.list[0] === copy.list[1]);
}

async function retained() {
  const u = new URL("https://demo.test/beat?a=4");
  const params = u.searchParams;
  await new Promise<void>((resolve) => setTimeout(resolve, 5));
  params.set("a", "5");
  return u.search + " " + (params === u.searchParams);
}

function path() {
  const src = new Path2D("M1 2 L3 4");
  const path = new Path2D();
  path.addPath(src, new DOMMatrix().translateSelf(10, 5));
  const parts = path.toSegments();
  return parts.length + " " + parts[1] + " " + parts[2] + " " + parts[4] + " " + parts[5];
}

function pixels() {
  const image = new ImageData(2, 1);
  image.data[3] = 192;
  const shared = new ImageData(image.data, 1);
  return image.colorSpace + " " + shared.width + " " + shared.height + " " + shared.data[3];
}

function browser() {
  return navigator.platform + " " + (navigator.userAgent.length > 0) + " " + (navigator.language.length > 0);
}

function xml() {
  const note = document.createElement("note");
  Object.defineProperty(note, "namespaceURI", { value: null });
  note.appendChild(document.createTextNode("a & b"));
  return new XMLSerializer().serializeToString(note);
}

function element() {
  const label = document.createElement("span");
  label.style.color = "purple";
  return label.tagName + " " + label.style.color;
}

interface Probe {
  label: string;
  read: () => string | Promise<string>;
}
const groups: Probe[][] = [
  [
    { label: "URL", read: url },
    { label: "URLSearchParams", read: params },
    { label: "URLPattern", read: pattern },
    { label: "Headers", read: headers },
    { label: "Header rejection", read: invalid },
    { label: "Text codec", read: codec },
    { label: "Encode into", read: into },
    { label: "Base64", read: base64 },
    { label: "Blob", read: blob },
    { label: "File", read: file },
    { label: "FormData", read: form },
    { label: "URL across timer", read: retained },
    { label: "Path2D", read: path },
    { label: "ImageData", read: pixels },
  ],
  [
    { label: "Request", read: request },
    { label: "Response", read: response },
    { label: "Data fetch", read: dataFetch },
    { label: "Local fetch", read: localFetch },
    { label: "Blob fetch", read: blobFetch },
    { label: "Events", read: events },
    { label: "Abort", read: abort },
    { label: "DOMException", read: exception },
    { label: "Geometry", read: geometry },
    { label: "Performance", read: clock },
    { label: "Stream", read: stream },
    { label: "Structured clone", read: clone },
    { label: "Navigator", read: browser },
    { label: "XMLSerializer", read: xml },
    { label: "Document", read: element },
  ],
];
const result = ref("Select an API");
const title = ref("Result");
const runs = ref(0);
async function run(probe: Probe) {
  const id = ++runs.value;
  title.value = probe.label + " / " + id;
  result.value = "Running";
  try {
    const value = await probe.read();
    if (runs.value === id) result.value = value;
  } catch (e) {
    if (runs.value === id) result.value = "Error " + String(e);
  }
}
</script>

<template>
  <main>
    <h1>Web APIs</h1>
    <section>
      <span>{{ title }}</span>
      <strong>{{ result }}</strong>
    </section>
    <div class="columns">
      <div v-for="group in groups" class="column">
        <button v-for="probe in group" @click="run(probe)">{{ probe.label }}</button>
      </div>
    </div>
  </main>
</template>

<style>
main {
  display: flex;
  flex-direction: column;
  gap: 18px;
  height: 100%;
  padding: 28px;
  background: #101a25;
  color: #f2f6f7;
  font-size: 15px;
}
h1 {
  margin: 0;
  font-size: 32px;
  font-weight: 650;
}
section {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 16px;
  background: #173736;
  border-radius: 12px;
}
span {
  color: #8ce5ce;
  font-size: 13px;
}
strong {
  font-size: 16px;
}
.columns {
  display: flex;
  gap: 12px;
}
.column {
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex: 1;
}
button {
  height: 30px;
  border-radius: 8px;
  color: #ecf4fd;
  background: #203046;
}
button:hover {
  background: #294669;
}
</style>
