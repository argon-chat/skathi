import { dlopen, NativeCallback, type NativePointer } from "skathi:ffi";
import { dirs, fs, Path, type FileChange } from "skathi:fs";
import { ImageDecoder, ImageEncoder } from "skathi:image";
import { network, TcpSocket } from "skathi:network";
import { os } from "skathi:os";
import { Process } from "skathi:process";
import type { Ask, Reply, Report } from "./messages";

declare const self: DedicatedWorkerGlobalScope<Ask, Reply>;

const until = async (done: () => boolean, ms = 10_000): Promise<boolean> => {
  for (const end = Date.now() + ms; !done(); await new Promise<void>((resume) => setTimeout(resume, 20))) {
    if (Date.now() > end) return false;
  }
  return true;
};

async function files(): Promise<Report["fs"]> {
  const root = Path.join(dirs.data, "workers-io");
  await fs.remove(root, { recursive: true, missingOk: true });
  await fs.createDir(Path.join(root, "sub"), { recursive: true });
  const changes: FileChange[] = [];
  const watcher = await fs.watch(root, { recursive: true });
  watcher.onchange = (event) => changes.push(...event.changes);
  const a = Path.join(root, "a.txt");
  await fs.write(a, "hello from a worker");
  await fs.write(Path.join(root, "sub", "b.txt"), "b");
  const read = await fs.readText(a);
  const walked: string[] = [];
  for await (const entry of fs.walk(root)) walked.push(Path.relative(root, entry.path).replaceAll("\\", "/"));
  const watched = await until(() => changes.some((c) => c.path === a));
  watcher.close();
  await fs.remove(root, { recursive: true });
  return { read, walked: walked.sort(), watched };
}

/** A red and a blue pixel. */
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8AAQv8BD/kD/YURmXYAAAAASUVORK5CYII=";

async function image(): Promise<Report["image"]> {
  const file = Uint8Array.from(atob(PNG), (c) => c.charCodeAt(0));
  const first = (await new ImageDecoder({ data: file, type: "image/png" }).decode()).image;
  const png = await ImageEncoder.encode(first, { type: "image/png" });
  const { image } = await new ImageDecoder({ data: png, type: "image/png" }).decode();
  return { size: [image.width, image.height], pixels: [...image.pixels] };
}

async function process(): Promise<Report["process"]> {
  const ran = await Process.exec("bun", ["-e", "console.log('from bun')"]);
  return { stdout: ran.stdout.trim(), code: ran.code };
}

const int32 = (pointer: NativePointer) => new Int32Array(pointer.read(4).buffer)[0]!;

/** A callback the system's thread pool calls: with no timer pending, only its call wakes this worker. */
async function pool(): Promise<Report["ffi"]["pool"]> {
  if (os.platform !== "win32") return null;
  const kernel = dlopen("kernel32", {
    TrySubmitThreadpoolCallback: { args: ["pointer", "pointer", "pointer"], returns: "i32" },
  });
  let calls = 0;
  let resolve = () => {};
  const all = new Promise<void>((done) => (resolve = done));
  const work = new NativeCallback(
    () => {
      if (++calls === 3) resolve();
    },
    { args: ["pointer", "pointer"] },
  );
  for (let i = 0; i < 3; i++) kernel.symbols.TrySubmitThreadpoolCallback(work.pointer, null, null);
  await all;
  work.close();
  return { calls };
}

async function native(): Promise<Report["ffi"]> {
  const crt = dlopen("crt", {
    strlen: { args: ["cstring"], returns: "usize" },
    abs: { args: ["i32"], returns: "i32", nonblocking: true },
    qsort: { args: ["buffer", "usize", "usize", "pointer"] },
  });
  const descending = new NativeCallback((a, b) => int32(b) - int32(a), {
    args: ["pointer", "pointer"],
    returns: "i32",
  });
  const numbers = new Int32Array([2, 3, 1]);
  crt.symbols.qsort(numbers, numbers.length, 4, descending.pointer);
  descending.close();
  return {
    strlen: String(crt.symbols.strlen("hello")),
    abs: await crt.symbols.abs(-7),
    sorted: [...numbers],
    pool: await pool(),
  };
}

async function socket(port: number): Promise<Report["network"]> {
  await using connection = await TcpSocket.connect({ host: "127.0.0.1", port });
  const writer = connection.writable.getWriter();
  await writer.write("ping");
  const reader = connection.readable.getReader();
  let echo = "";
  const decoder = new TextDecoder();
  while (echo.length < 4) {
    const { value, done } = await reader.read();
    if (done || !value) break;
    echo += decoder.decode(value, { stream: true });
  }
  reader.releaseLock();
  return { echo, online: typeof network.online, type: typeof navigator.connection.type };
}

self.onmessage = async (event) => {
  const ask = event.data;
  if (ask.kind === "echo") {
    self.postMessage({ echo: (await socket(ask.port)).echo });
    return;
  }
  if (ask.kind === "listen") {
    const heard: string[] = [];
    for (const type of ["change", "online", "offline"]) network.addEventListener(type, () => heard.push(type));
    self.postMessage({ listening: true });
    await until(() => heard.includes("change"));
    self.postMessage({ heard });
    return;
  }
  self.postMessage({
    report: {
      fs: await files(),
      image: await image(),
      process: await process(),
      ffi: await native(),
      network: await socket(ask.port),
    },
  });
};
