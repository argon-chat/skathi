import { fs } from "skathi:fs";
import * as std from "skathi:fs";

declare const picked: string;

export const files = [
  fs.readText("C:/Data/Shared/notes.txt"),
  fs.write("C:/Data/Shared/notes.txt", "x"),
  fs.write("C:/Data/Out/report.txt", "x"),
  std.fs.copy("C:/Data/Shared/a.txt", "D:/Elsewhere/a.txt"),
  fs.readBytes(picked),
  fs.list("../relative"),
];
