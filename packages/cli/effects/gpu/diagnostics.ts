// Slang's diagnostics of a shader, said where the file as written has what they are about.

import type { Problem } from "../common/problem";
import type { Wrapper } from "./lower";
import { type Locator, readWriteMessage } from "./locate";
import type { Message, RunResult } from "./reflection";
import { preludeMessage } from "./scan";
import type { ShaderSource } from "./types";
import { SLANG_FORMATS, STORAGE_FORMATS } from "./webgpu";

const CORE_MODULE = /\.meta\.slang$/;
/** Slang's E36107: an entry point uses a core module function the target does not have. */
const UNAVAILABLE_IN_ENTRY_POINT = 36107;
/** Slang's E31101: `[SkFormat]` names no WGSL storage texel format. */
const UNKNOWN_FORMAT = 31101;
/** Slang's E56106, at the block that holds it: a read-write storage texture in a format WGSL only reads or writes. */
const READ_WRITE_REFUSED = 56106;

/**
 * Slang's core module checks how its functions are called with static assertions located in the module itself; such
 * an error is said at the first call in the shader's own file that its notes trace it to. An `Interlocked*` call,
 * which WGSL has no form of, is said at the call with what to write instead.
 */
function relocated(messages: Message[], sourceName: string): Message[] {
  const out: Message[] = [];
  for (let i = 0; i < messages.length; i++) {
    const m = messages[i]!;
    let end = i + 1;
    while (end < messages.length && messages[end]!.severity === "note") end++;
    const notes = messages.slice(i + 1, end);
    const used = m.code === UNAVAILABLE_IN_ENTRY_POINT ? notes.find((n) => n.file === sourceName) : undefined;
    const interlocked = used && /^see using of '(Interlocked\w+)'/.exec(used.message);
    if (used && interlocked) {
      out.push({
        ...used,
        severity: "error",
        message:
          `${interlocked[1]} cannot compile to WGSL, where an atomic is an atomic<T> value in storage or workgroup ` +
          "memory: declare the buffer RWStructuredBuffer<Atomic<uint>> (or a groupshared Atomic<uint>) and call " +
          ".add(), .load(), .store() or another Atomic<T> method on its elements",
      });
      i = end - 1;
      continue;
    }
    if (m.severity === "note" || !m.file || !CORE_MODULE.test(m.file)) {
      out.push(m);
      continue;
    }
    const call = notes.find((n) => n.file === sourceName);
    if (!call) {
      out.push(m);
      continue;
    }
    out.push({ ...m, file: call.file, line: call.line, column: call.column, call: true });
    i = end - 1;
  }
  return out;
}

function formatProblem(format: string): string {
  const supported = SLANG_FORMATS.join(", ");
  return STORAGE_FORMATS.has(format)
    ? `[SkFormat("${format}")]: WebGPU can store to ${format} where the device allows it, but Slang's WGSL output cannot declare it; use one of ${supported}`
    : `[SkFormat("${format}")] is not a storage texture format of WebGPU; use one of ${supported}`;
}

/** Slang's message, or what sk says of it. */
function messageOf(m: Message): string {
  const format = /format '([^']*)'/.exec(m.message)?.[1];
  if (m.code === READ_WRITE_REFUSED && format !== undefined) {
    return readWriteMessage(format, "write-only (WTexture2D, WTexture3D)");
  }
  const quoted = /'([^']*)'/.exec(m.message)?.[1];
  if (m.code === UNKNOWN_FORMAT && quoted !== undefined) return formatProblem(quoted);
  const prelude = /import of module '(sk|sk\.sample)' failed/.exec(m.message);
  return prelude ? preludeMessage(prelude[1]!) : m.message;
}

/** Slang's problems with `r`: lines from `wrapper.line` on are a pass's stages, said at its struct. */
export function problemsOf(r: RunResult, s: ShaderSource, wrapper: Wrapper | null, at: Locator | null): Problem[] {
  let problems: Problem[] = [];
  const inWrapper = new Set<Problem>();
  for (const m of relocated(r.messages, s.sourceName)) {
    if ((m.file === "sk.slang" || m.file === "sk/sample.slang") && m.message.startsWith("#error")) continue;
    const ours = m.file === s.sourceName;
    const generated = ours && wrapper && (m.line ?? 0) >= wrapper.line ? wrapper.struct : null;
    const line = generated ? (generated.line ?? 0) : (m.line ?? 0);
    const column = generated ? (generated.column ?? 0) : (m.column ?? 0);
    const message = messageOf(m);
    const located =
      ours && !generated && at
        ? m.call
          ? at.receiverField(line, column, message)
          : m.code === READ_WRITE_REFUSED
            ? at.readWriteField(line, column, message)
            : null
        : null;
    if (located) {
      problems.push(located);
      continue;
    }
    if (problems.some((p) => p.file === s.file && p.line === line && p.message === message)) continue;
    const problem: Problem = {
      severity: m.severity,
      file: ours ? s.file : (m.file ?? "<unknown>"),
      line,
      column,
      message,
    };
    if (generated) inWrapper.add(problem);
    problems.push(problem);
  }
  // The stages of a pass call into its struct: what is wrong there is said where it is written. Slang's
  // summaries ("import failed", "compilation ceased") name no file and do not count as that.
  if (problems.some((p) => p.severity === "error" && !inWrapper.has(p) && p.file !== "<unknown>"))
    problems = problems.filter((p) => !inWrapper.has(p));
  if (problems.some((p) => p.severity === "error" && p.file === s.file)) {
    problems = problems.filter((p) => p.file !== "<unknown>");
  }
  if (!problems.some((p) => p.severity === "error")) {
    problems.push({ severity: "error", file: s.file, line: 0, column: 0, message: r.diagnostics.trim() });
  }
  return problems;
}
