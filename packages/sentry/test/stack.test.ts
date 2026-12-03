import { expect, test } from "bun:test";
import { exceptionFromError } from "@sentry/core";
import { jscStackParser, parseJscStackLine } from "../src/stack";

test("reads named, anonymous, native, async and code frames", () => {
  expect(parseJscStackLine("render@sk://app.prod.js:8:938")).toEqual({
    function: "render",
    filename: "sk://app.prod.js",
    lineno: 8,
    colno: 938,
    in_app: true,
  });
  expect(parseJscStackLine("@sk://app.prod.js:8:1024")).toMatchObject({ function: "?", lineno: 8, colno: 1024 });
  expect(parseJscStackLine("forEach@[native code]")).toEqual({
    function: "forEach",
    filename: "[native code]",
    in_app: false,
  });
  expect(parseJscStackLine("[native code]")).toMatchObject({ function: "?", filename: "[native code]" });
  expect(parseJscStackLine("async load@sk://app.prod.js:3:7")).toMatchObject({ function: "load", lineno: 3 });
  expect(parseJscStackLine("global code@sk://app.prod.js:1:5")).toMatchObject({ function: "global code", colno: 5 });
  expect(parseJscStackLine("module code@sk://app.prod.js:2:1")).toMatchObject({ function: "module code", lineno: 2 });
  expect(parseJscStackLine("eval code@")).toBeUndefined();
  expect(parseJscStackLine("eval code@sk://app.prod.js:4:2")).toMatchObject({ function: "eval code" });
  expect(parseJscStackLine("fetchUser@https://example.com:8443/app.js:12:3")).toMatchObject({
    filename: "https://example.com:8443/app.js",
    lineno: 12,
    colno: 3,
  });
  expect(parseJscStackLine("TypeError: x is undefined")).toBeUndefined();
});

test("maps frames of the native image's input back to the bundle", () => {
  const sections = [
    { url: "./native-input.js", firstLine: 40, lastLine: 900, target: "sk://app.prod.js", lineOffset: 37 },
  ];
  expect(parseJscStackLine("render@./native-input.js:45:12", sections)).toMatchObject({
    filename: "sk://app.prod.js",
    lineno: 8,
    colno: 12,
  });
  expect(parseJscStackLine("admit@./native-input.js:3:1", sections)).toMatchObject({
    filename: "./native-input.js",
    lineno: 3,
  });
});

test("keeps the first line, which is a frame in JSC, and puts the throwing frame last", () => {
  const error = new Error("boom");
  error.stack = ["inner@sk://app.prod.js:8:10", "outer@sk://app.prod.js:9:20", "global code@sk://app.prod.js:1:1"].join(
    "\n",
  );
  const frames = exceptionFromError(jscStackParser(), error).stacktrace?.frames ?? [];
  expect(frames.map((f) => f.function)).toEqual(["global code", "outer", "inner"]);
});
