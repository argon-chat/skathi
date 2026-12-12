import { dirs, fs, Path, type FileChange, type FileHandle, type FileSystemError } from "skathi:fs";
import { NativeBuffer } from "skathi:memory";
import { os } from "skathi:os";

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as FileSystemError).code ?? (e as Error).name;
  }
};

export async function files() {
  const root = Path.join(dirs.data, "fs-spec");
  await fs.createDir(Path.join(root, "nested", "deep"), { recursive: true });
  const notes = Path.join(root, "notes.txt");
  await fs.write(notes, "first line\n");
  await fs.append(notes, new TextEncoder().encode("second line\n"));
  const text = await fs.readText(notes);
  const bytes = await fs.readBytes(notes);

  const settings = Path.join(root, "settings.json");
  await fs.write(settings, JSON.stringify({ a: 1 }), { atomic: true });
  await fs.write(settings, JSON.stringify({ a: 2 }), { atomic: true });
  const exclusive = await code(() => fs.write(settings, "x", { exclusive: true }));
  const saved = await fs.readText(settings);

  const renamed = Path.join(root, "nested", "moved.txt");
  await fs.rename(notes, renamed);
  const copied = Path.join(root, "copy.txt");
  await fs.copy(renamed, copied);
  const overwrite = await code(() => fs.copy(renamed, copied));
  const listed = (await fs.list(root)).map((e) => `${e.name}:${e.kind}`).sort();
  const info = await fs.stat(copied);

  const temp = await fs.createTemp({ prefix: "spec-", suffix: ".tmp" });
  const tempInside = Path.dirname(temp) === dirs.temp && Path.basename(temp).startsWith("spec-");

  const lent = NativeBuffer.alloc(4);
  new Uint8Array(lent.buffer).set([1, 2, 3, 4]);
  const lentRefused = await code(() => fs.write(Path.join(os.homedir, "sk-fs-spec-forbidden.bin"), lent));
  const lentBack = [lent.byteLength, new Uint8Array(lent.buffer)[3]];
  lent.free();

  const badOption = await fs
    .remove(root, {
      get recursive(): boolean {
        throw new Error("option getter");
      },
    })
    .then(
      () => "removed",
      (e: unknown) => (e as Error).message,
    );
  const keptAfterBadOption = await fs.exists(root);

  await fs.remove(root, { recursive: true });
  const gone = await fs.exists(root);
  const missing = await code(() => fs.readText(notes));

  return {
    text,
    size: bytes.length,
    saved,
    exclusive,
    overwrite,
    listed,
    copiedSize: info.size,
    kind: info.kind,
    tempInside,
    gone,
    missing,
    lent: [lentRefused, ...lentBack],
    badOption: [badOption, keptAfterBadOption],
    forbidden: [
      await code(() => fs.write(Path.join(os.homedir, "sk-fs-spec-forbidden.txt"), "x")),
      await code(() => fs.readText(`${dirs.data}/../../../sk-fs-spec-escape.txt`)),
      await code(() => fs.exists(Path.join(os.tmpdir, "sk-fs-spec-outside"))),
    ],
  };
}

/** The spec made `big` in `dirs.data` and `tree` with a link out of it; `outside` is not allowed. */
export async function fileStreams(big: string, size: number, outside: string) {
  const root = Path.join(dirs.data, "streams");
  await fs.createDir(root, { recursive: true });

  const copy = Path.join(root, "copy.bin");
  await fs.readable(big, { start: 1000, end: size - 1000, chunkSize: 1024 * 1024 }).pipeTo(fs.writable(copy));

  const refusedRead = await code(async () => {
    await fs.readable(outside).getReader().read();
  });
  const refusedWrite = await code(() => fs.writable(outside).getWriter().write("x"));
  const thrown = (() => {
    try {
      fs.readable("relative.txt");
      return "returned";
    } catch (e) {
      return (e as Error).name;
    }
  })();

  const settings = Path.join(root, "settings.json");
  await fs.write(settings, "old");
  const atomic = fs.writable(settings, { atomic: true }).getWriter();
  await atomic.write("new");
  const beforeClose = await fs.readText(settings);
  await atomic.close();
  const afterClose = await fs.readText(settings);
  const aborted = fs.writable(settings, { atomic: true }).getWriter();
  await aborted.write("half");
  await aborted.abort();
  const afterAbort = await fs.readText(settings);
  const fresh = fs.writable(Path.join(root, "fresh.txt")).getWriter();
  await fresh.write("x");
  await fresh.abort();
  const exclusive = await code(() => fs.writable(settings, { exclusive: true }).getWriter().write("x"));
  const ownFile = await code(async () => {
    const writer = fs.writable(settings).getWriter();
    await writer.write(await fs.file(settings));
    await writer.close();
  });
  const keptOwn = await fs.readText(settings);
  const left = (await fs.list(root)).map((e) => e.name).sort();

  const lazyPath = Path.join(root, "lazy.txt");
  const untouched = fs.writable(lazyPath);
  await new Promise<void>((done) => setTimeout(() => done(), 100));
  const beforeWrite = await fs.exists(lazyPath);
  await untouched.abort();
  const afterLazyAbort = await fs.exists(lazyPath);
  await fs.writable(lazyPath).close();
  const lazy = [beforeWrite, afterLazyAbort, (await fs.readBytes(lazyPath)).length];

  const handlePath = Path.join(root, "handle.bin");
  const handle = await fs.open(handlePath, { write: true, create: true });
  const queued = [
    handle.write("hello world"),
    handle.write("HELLO", { at: 0 }),
    handle.read(5, { at: 6 }),
    handle.write("!"),
    handle.stat(),
  ] as const;
  const [wrote, , atSix, , info] = await Promise.all(queued);
  const own = await handle.read(10);
  const whole = new TextDecoder().decode(await handle.read(100, { at: 0 }));
  const end = (await handle.read(10, { at: 100 })).length;
  const appending = await fs.open(handlePath, { append: true });
  const atAppend = [await code(() => appending.write("x", { at: 0 })), await code(() => appending.truncate(0))];
  await appending.close();
  const reading = await fs.open(handlePath);
  const zeroRead = await code(() => reading.read(0));
  const readOnlySync = await code(() => reading.sync());
  await reading.close();
  const disposable = typeof Symbol.asyncDispose === "symbol" && typeof handle[Symbol.asyncDispose] === "function";
  const closing = handle.close();
  const afterClose2 = await code(() => handle.read(1));
  await closing;
  const handles: FileHandle[] = [];
  let limit = "none";
  for (let i = 0; i < 300; i++) {
    try {
      handles.push(await fs.open(handlePath));
    } catch (e) {
      limit = `${i}:${(e as FileSystemError).code}`;
      break;
    }
  }
  await Promise.all(handles.map((h) => h.close()));
  const reopened = await code(async () => (await fs.open(handlePath)).close());
  const handleOutside = await code(() => fs.open(outside));

  const file = await fs.file(big);
  const head = new Uint8Array(await file.slice(0, 4).arrayBuffer());
  const fetched = await (await fetch(URL.createObjectURL(await fs.file(settings)))).text();

  const tree = Path.join(dirs.data, "tree");
  const walked: string[] = [];
  for await (const e of fs.walk(tree)) walked.push(`${Path.relative(tree, e.path).replaceAll("\\", "/")}:${e.kind}`);
  const globbed: string[] = [];
  for await (const e of fs.walk(tree, { glob: "**/*.txt" })) globbed.push(e.name);
  const shallow: string[] = [];
  for await (const e of fs.walk(tree, { depth: 1 })) shallow.push(e.name);
  const walkOutside = await code(() => fs.walk(Path.dirname(outside))[Symbol.asyncIterator]().next());

  return {
    refused: [refusedRead, refusedWrite, thrown],
    atomic: [beforeClose, afterClose, afterAbort, exclusive],
    ownFile: [ownFile, keptOwn],
    lazy,
    left,
    handle: {
      wrote,
      atSix: new TextDecoder().decode(atSix),
      size: info.size,
      own: new TextDecoder().decode(own),
      whole,
      end,
      atAppend,
      zeroRead,
      readOnlySync,
      disposable,
      afterClose: afterClose2,
      limit,
      reopened,
      outside: handleOutside,
    },
    file: { size: file.size, name: file.name, head: [...head], fetched },
    walk: { walked, globbed: globbed.sort(), shallow, outside: walkOutside },
  };
}

const until = async (done: () => boolean, ms = 10_000): Promise<boolean> => {
  for (const end = Date.now() + ms; !done() && Date.now() < end;) {
    await new Promise<void>((resume) => setTimeout(() => resume(), 25));
  }
  return done();
};

/** `outside` is a folder the app may not read. */
export async function fileWatch(outside: string) {
  const root = Path.join(dirs.data, "watch");
  await fs.createDir(Path.join(root, "sub"), { recursive: true });
  const tree: FileChange[] = [];
  const watcher = await fs.watch(root, { recursive: true });
  watcher.onchange = (event) => {
    tree.push(...event.changes);
  };
  const a = Path.join(root, "a.txt");
  const deep = Path.join(root, "sub", "deep.txt");
  await fs.write(a, "1");
  await fs.write(deep, "1");
  const sawTree = await until(() => tree.some((c) => c.path === a) && tree.some((c) => c.path === deep));
  await fs.remove(a);
  const sawRemoved = await until(() => tree.some((c) => c.path === a && c.kind === "removed"));
  watcher.close();
  const before = tree.length;
  await fs.write(Path.join(root, "late.txt"), "1");
  await new Promise<void>((resume) => setTimeout(() => resume(), 300));
  const afterClose = tree.length - before;

  const settings = Path.join(root, "settings.json");
  await fs.write(settings, "{}");
  const single = await fs.watch(settings);
  const seen: FileChange[] = [];
  let stop = false;
  const iterating = (async () => {
    for await (const changes of single) {
      seen.push(...changes);
      if (stop) break;
    }
    return true;
  })();
  const saves: number[] = [];
  for (let round = 0; round < 3; round++) {
    const had = seen.length;
    await fs.write(settings, JSON.stringify({ round }), { atomic: true });
    await until(() => seen.length > had);
    saves.push(seen.length - had);
    await fs.write(Path.join(root, "sub", "noise.txt"), String(round));
  }
  stop = true;
  await fs.write(settings, "{}", { atomic: true });
  const broke = await Promise.race([
    iterating,
    new Promise<false>((resume) => setTimeout(() => resume(false), 10_000)),
  ]);
  if (!broke) single.close();
  const ended = (await single[Symbol.asyncIterator]().next()).done === true;

  return {
    sawTree,
    sawRemoved,
    afterClose,
    saves,
    singlePaths: [...new Set(seen.map((c) => c.path === settings))],
    singleKinds: [...new Set(seen.map((c) => c.kind))].sort(),
    broke,
    ended,
    disposable: typeof single[Symbol.dispose] === "function",
    outside: await code(() => fs.watch(outside)),
    missing: await code(() => fs.watch(Path.join(root, "missing"))),
  };
}
