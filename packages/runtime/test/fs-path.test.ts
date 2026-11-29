import { describe, expect, test } from "bun:test";
import { pathRules } from "../src/std/fs-path";

const posix = pathRules(false);
const win = pathRules(true);

describe("skathi:fs Path, POSIX rules", () => {
  test("join and normalize resolve dots without climbing above the root", () => {
    expect(posix.join("/a/b", "../c", "./d.txt")).toBe("/a/c/d.txt");
    expect(posix.join("/a", "..", "..", "x")).toBe("/x");
    expect(posix.normalize("a/../../b//")).toBe("../b");
    expect(posix.join("a", "", "b")).toBe("a/b");
    expect(posix.join()).toBe(".");
    expect(posix.normalize("a\\b")).toBe("a\\b");
  });

  test("parts of a path", () => {
    expect(posix.dirname("/a/b/c.txt")).toBe("/a/b");
    expect(posix.dirname("/a")).toBe("/");
    expect(posix.dirname("c.txt")).toBe(".");
    expect(posix.basename("/a/b/c.txt", ".txt")).toBe("c");
    expect(posix.basename("/a/b/")).toBe("b");
    expect([posix.extname("a.tar.gz"), posix.extname(".bashrc"), posix.extname("a")]).toEqual([".gz", "", ""]);
  });

  test("absolute and relative", () => {
    expect([posix.isAbsolute("/x"), posix.isAbsolute("x"), posix.isAbsolute("C:\\x")]).toEqual([true, false, false]);
    expect(posix.relative("/a/b/c", "/a/d")).toBe("../../d");
    expect(posix.relative("/a/B", "/a/b")).toBe("../b");
    expect(posix.relative("/a", "/a")).toBe("");
  });
});

describe("skathi:fs Path, Windows rules", () => {
  test("both separators split, and the result uses backslashes", () => {
    expect(win.join("C:\\Users", "me/Documents", "..", "x.txt")).toBe("C:\\Users\\me\\x.txt");
    expect(win.normalize("c:/a/./b/../c/")).toBe("C:\\a\\c");
    expect(win.join("C:\\", "..", "x")).toBe("C:\\x");
    expect(win.normalize("//server/share/a/../b")).toBe("\\\\server\\share\\b");
    expect(win.join("\\\\server\\share", "..", "x")).toBe("\\\\server\\share\\x");
  });

  test("parts of a path", () => {
    expect(win.dirname("C:\\a\\b.txt")).toBe("C:\\a");
    expect(win.dirname("C:\\a")).toBe("C:\\");
    expect(win.dirname("\\\\server\\share\\x")).toBe("\\\\server\\share\\");
    expect(win.basename("C:/a/report.PDF", ".PDF")).toBe("report");
    expect(win.extname("C:\\a.b\\c")).toBe("");
  });

  test("only a drive path or a share is absolute", () => {
    expect(
      ["C:\\x", "C:/x", "\\\\server\\share\\x", "C:x", "\\x", "x", "\\\\?\\C:\\x", "//./C:/x"].map((p) =>
        win.isAbsolute(p),
      ),
    ).toEqual([true, true, true, false, false, false, false, false]);
  });

  test("relative compares without case and across drives gives the target", () => {
    expect(win.relative("C:\\Users\\Me\\A", "c:\\users\\me\\b\\c")).toBe("..\\b\\c");
    expect(win.relative("C:\\a", "D:\\b")).toBe("D:\\b");
  });
});
