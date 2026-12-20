// Every dialog here runs on its own dialog thread as a real one would, owned and queued the same
// way, and waits for `app.answerDialog()` instead of a person.

import { afterAll, describe, expect as bunExpect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, launch, needs, SkCommandError } from "../src/index";

const T = 30_000;
const DIALOGS = await needs("dialogs");
const FS = await needs("fs");
const app = await launch({
  app: "packages/test/fixtures/files/src/main.ts",
  window: [480, 300],
  label: "files",
});

const scratch = join(tmpdir(), `sk-test-files-${process.pid}`);
rmSync(scratch, { recursive: true, force: true });
mkdirSync(join(scratch, "folder", "sub"), { recursive: true });
const one = join(scratch, "one.txt");
const two = join(scratch, "two.txt");
const edit = join(scratch, "edit.txt");
writeFileSync(one, "first file\n");
writeFileSync(two, "второй\n");
writeFileSync(edit, "original");
writeFileSync(join(scratch, "folder", "a.txt"), "a");
writeFileSync(join(scratch, "folder", "b.bin"), new Uint8Array([1, 2, 3]));
const saved = join(scratch, "saved.csv");
afterAll(async () => {
  await app.close();
  rmSync(scratch, { recursive: true, force: true });
});

async function until<V>(read: () => Promise<V>, pred: (v: V) => boolean, ms = 5_000): Promise<V> {
  const deadline = Date.now() + ms;
  for (;;) {
    const v = await read();
    if (pred(v) || Date.now() > deadline) return v;
    await new Promise((r) => setTimeout(r, 50));
  }
}

type State = { events: string[]; results: Record<string, any> };
const state = () => app.eval("JSON.stringify(__SK_TEST_FILES__)").then((s) => JSON.parse(s) as State);
const result = (key: string) => until(state, (s) => s.results[key] !== undefined).then((s) => s.results[key]);

describe.skipIf(!DIALOGS)("file dialogs on the host (SK_DIALOGS=scripted)", () => {
  test(
    "without a gesture every picker rejects with SecurityError, and no dialog is made",
    async () => {
      await expect(app.locator("#status")).toHaveText("ready");
      // First, before any click has given the page an activation.
      await app.eval(`__SK_TEST_FILES__.run("nogesture")`);
      bunExpect(await result("nogesture")).toBe("SecurityError|SecurityError|SecurityError");
      bunExpect(await app.dialogs()).toEqual([]);
    },
    T,
  );

  test(
    "a real click on <input type=file> asks for files; the answer is a FileList, then input and change",
    async () => {
      await app.locator("#pick").click({ real: true });
      const d = await app.waitForDialog();
      bunExpect(d.what).toBe("picker");
      bunExpect(d.kind).toBe("open");
      bunExpect(d.multiple).toBe(true);
      bunExpect(d.filters.some((f) => f.spec.includes("*.txt"))).toBe(true);

      // A path the OS dialog would not accept is refused, and the dialog waits.
      await bunExpect(app.answerDialog(d.id, join(scratch, "missing.txt"))).rejects.toBeInstanceOf(SkCommandError);
      bunExpect((await app.dialogs()).map((x) => x.id)).toEqual([d.id]);

      await app.answerDialog(d.id, [one, two]);
      const change = await result("change");
      bunExpect(change.count).toBe(2);
      bunExpect(change.value).toBe("C:\\fakepath\\one.txt");
      bunExpect(change.files.map((f: any) => [f.name, f.reader, f.text])).toEqual([
        ["one.txt", "first file\n", "first file\n"],
        ["two.txt", "второй\n", "второй\n"],
      ]);
      bunExpect(change.files[0].type).toBe("text/plain");
      bunExpect((await state()).events).toEqual(["input", "change"]);
    },
    T,
  );

  test(
    "a <label for> opens the same picker; a cancel is a `cancel` event",
    async () => {
      await app.locator("#label").click();
      const d = await app.waitForDialog();
      bunExpect(d.kind).toBe("open");
      await app.cancelDialog(d.id);
      const s = await until(state, (s) => s.events.length > 2);
      bunExpect(s.events).toEqual(["input", "change", "cancel"]);
      // A dismissal keeps what was chosen before, as Chromium does.
      bunExpect(await app.eval(`document.querySelector("#pick").files.length`)).toBe(2);
    },
    T,
  );

  test(
    "showOpenFilePicker: a handle reads and writes the picked file; a structuredClone is the same entry",
    async () => {
      await app.locator("#open").click();
      const d = await app.waitForDialog();
      bunExpect(d.kind).toBe("open");
      bunExpect(d.multiple).toBe(false);
      await app.answerDialog(d.id, edit);
      const open = await result("open");
      bunExpect(typeof open).toBe("object");
      bunExpect(open).toMatchObject({
        kind: "file",
        name: "edit.txt",
        permission: "granted",
        before: "original",
        after: "changed",
        cloneIsHandle: true,
        cloneSame: true,
        clonePermission: "granted",
        cloneText: "changed",
        keys: [],
        json: "{}",
      });
      bunExpect(readFileSync(edit, "utf8")).toBe("changed");
    },
    T,
  );

  test(
    "showDirectoryPicker: the folder's entries, by name and kind",
    async () => {
      await app.locator("#dir").click();
      const d = await app.waitForDialog();
      bunExpect(d.kind).toBe("folder");
      await app.answerDialog(d.id, join(scratch, "folder"));
      bunExpect(await result("dir")).toEqual({
        kind: "directory",
        name: "folder",
        entries: ["directory:sub", "file:a.txt", "file:b.bin"],
      });
    },
    T,
  );

  test.skipIf(!FS)(
    "skathi:fs reads and watches a picked folder without gaining write access",
    async () => {
      const path = join(scratch, "folder");
      await app.locator("#watch").click();
      const d = await app.waitForDialog();
      await app.answerDialog(d.id, path);
      bunExpect(await result("watch")).toEqual({ absolute: true, text: "a", write: "NotAllowedError" });
    },
    T,
  );

  test(
    "<a download> on a blob: URL is a Save As, and the bytes land where the user saved them",
    async () => {
      await app.locator("#dl").click();
      const d = await app.waitForDialog();
      bunExpect(d.what).toBe("download");
      bunExpect(d.kind).toBe("save");
      bunExpect(d.suggestedName).toBe("report.csv");
      await app.answerDialog(d.id, saved);
      await until(
        async () => existsSync(saved) && readFileSync(saved, "utf8"),
        (v) => v === "a,b\n1,2\n",
      );
      bunExpect(readFileSync(saved, "utf8")).toBe("a,b\n1,2\n");
      const { entries } = await app.logs(0);
      bunExpect(
        entries.filter((e) => e.text.includes("<a download>: the file is saved through a Save As")).length,
      ).toBe(1);
    },
    T,
  );

  test(
    "a created <input type=file> that is never inserted still picks when clicked",
    async () => {
      await app.locator("#loose-pick").click();
      const d = await app.waitForDialog();
      bunExpect(d.what).toBe("picker");
      bunExpect(d.multiple).toBe(false);
      await app.answerDialog(d.id, one);
      bunExpect(await result("loosePick")).toEqual(["one.txt"]);
    },
    T,
  );

  test(
    "a created <a download> that is never inserted still saves when clicked, after its URL is revoked",
    async () => {
      const target = join(scratch, "loose.txt");
      await app.locator("#loose-save").click();
      const d = await app.waitForDialog();
      bunExpect(d.what).toBe("download");
      bunExpect(d.suggestedName).toBe("loose.txt");
      await app.answerDialog(d.id, target);
      bunExpect(
        await until(
          async () => existsSync(target) && readFileSync(target, "utf8"),
          (v) => v === "loose",
        ),
      ).toBe("loose");
    },
    T,
  );

  test(
    "no absolute path reached JS, and nothing broken was logged",
    async () => {
      const all = await app.eval("JSON.stringify(__SK_TEST_FILES__)");
      bunExpect(all.toLowerCase()).not.toContain(scratch.toLowerCase().replaceAll("\\", "\\\\"));
      bunExpect(all.toLowerCase()).not.toContain(scratch.toLowerCase());
      bunExpect(await app.dialogs()).toEqual([]);
      await app.expectNoErrors();
    },
    T,
  );
});

test(
  "an imported .toml file is what TOML.parse gives for its text",
  async () => {
    const text = readFileSync(join(import.meta.dir, "..", "fixtures", "files", "src", "settings.toml"), "utf8");
    const got = JSON.parse(await app.eval(`__SK_TEST_FILES__.toml(${JSON.stringify(text)})`));
    bunExpect(got.same).toBe(true);
    bunExpect(got.shape).toEqual({
      title: "string",
      big: "bigint",
      small: "bigint",
      ratio: "number",
      missing: "number",
      zero: "number",
      when: "Date",
      local: "Temporal.PlainDateTime",
      day: "Temporal.PlainDate",
      alarm: "Temporal.PlainTime",
      window: { size: ["number", "number"], inline: { a: "number", b: ["boolean", "string"] } },
      servers: [{ name: "string" }, { name: "string", port: "number" }],
    });
  },
  T,
);
