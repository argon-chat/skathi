import { createStackParser, UNKNOWN_FUNCTION, type StackFrame, type StackParser } from "@sentry/core";
import type { SourceSection } from "@skathi-native/runtime/std/diagnostics";

const NATIVE = "[native code]";
const LOCATION = /^(.*?)(?::(\d+))?(?::(\d+))?$/;

/** One line of JavaScriptCore's `Error.stack`: `fn@url:line:column`, `@url:…`, `fn@[native code]`. */
export function parseJscStackLine(line: string, sections: readonly SourceSection[] = []): StackFrame | undefined {
  const text = line.trim();
  if (!text) return undefined;
  const at = text.indexOf("@");
  if (at < 0 && text !== NATIVE) return undefined;
  let name = at < 0 ? "" : text.slice(0, at).trim();
  if (name === "async") name = "";
  else if (name.startsWith("async ")) name = name.slice(6).trim();
  const fn = name || UNKNOWN_FUNCTION;
  const location = at < 0 ? text : text.slice(at + 1).trim();
  if (location === NATIVE) return { function: fn, filename: NATIVE, in_app: false };
  const match = LOCATION.exec(location);
  if (!match?.[1]) return undefined;
  let filename = match[1];
  let lineno = match[2] === undefined ? undefined : Number(match[2]);
  if (lineno !== undefined) {
    for (const section of sections) {
      if (section.url === filename && lineno >= section.firstLine && lineno <= section.lastLine) {
        filename = section.target;
        lineno -= section.lineOffset;
        break;
      }
    }
  }
  const frame: StackFrame = { function: fn, filename, in_app: true };
  if (lineno !== undefined) frame.lineno = lineno;
  if (match[3] !== undefined) frame.colno = Number(match[3]);
  return frame;
}

/**
 * A stack parser for JavaScriptCore, whose `Error.stack` has no `Name: message` line, so nothing is skipped;
 * frames inside `sections` are moved back to the script they came from.
 */
export function jscStackParser(sections: readonly SourceSection[] = []): StackParser {
  const parse = createStackParser([50, (line) => parseJscStackLine(line, sections)]);
  return (stack, _skipFirstLines, framesToPop) => parse(stack, 0, framesToPop);
}
