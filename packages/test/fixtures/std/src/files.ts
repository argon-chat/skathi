import { dirs, fs, Path, type FileSystemError } from "skathi:fs";
import { NativeBuffer } from "skathi:memory";
import { os } from "skathi:os";

const code = async (run: () => Promise<unknown>): Promise<string> => {
  try {
    await run();
    return "ok";
  } catch (e) {
    return (e as FileSystemError).code ?? String(e);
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
