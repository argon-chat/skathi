/** `debug` for a person or an agent: waiting for a pause, and its replies as text. */

export interface Reply {
  ok?: boolean;
  data?: unknown;
  error?: string;
  /** The command led to a pause; its result follows. */
  pending?: boolean;
}

interface Place {
  url: string;
  module?: string;
  file?: string;
  line: number;
  column: number;
  outdated?: boolean;
  unmapped?: string;
  context?: string;
}

interface Context {
  context: string;
  label?: string;
  paused?: number;
  unavailable?: string;
}

interface Value {
  type: string;
  text?: string;
  class?: string;
  size?: number;
  object?: string;
}

interface Breakpoint {
  breakpoint: number;
  session: string;
  url: string;
  line: number;
  column?: number;
  condition?: string;
  log?: string;
  places: Place[];
  note?: string;
  error?: string;
}

interface DomBreakpoint {
  breakpoint: number;
  node: number;
  label: string;
  on: string;
  waits?: boolean;
  note?: string;
}

interface State {
  context: string;
  contexts?: Context[];
  attached: boolean;
  requested?: boolean;
  refused?: string;
  paused: {
    pause: number;
    reason: string;
    breakpoint?: number;
    dom?: DomBreakpoint;
    attribute?: string;
    exception?: Value;
    function: string;
    place: Place | null;
    code?: string;
  } | null;
  exceptions: string;
  breakpoints: Breakpoint[];
  domBreakpoints?: DomBreakpoint[];
  finished?: { pause: number; command: string; reply: Reply };
}

interface Stack {
  selected: number;
  frames: { frame: number; function: string; place: Place | null; internal?: boolean }[];
  total: number;
  awaiting?: { function: string; place: Place | null }[];
}

interface Variable {
  name: string;
  value?: Value;
  readOnly?: boolean;
}

interface Scopes {
  this: Value;
  scopes: {
    scope: number;
    kind: string;
    local: boolean;
    function?: string;
    variables?: Variable[];
    total?: number;
    object?: string;
  }[];
}

interface Properties {
  properties: (Variable & { getter?: string; setter?: string; symbol?: boolean })[];
  total: number;
  prototype?: Value;
}

interface Evaluated {
  result: Value;
  threw: boolean;
}

interface Scripts {
  scripts: { script: number; url: string; module?: string; lines: number; internal?: boolean; files?: string[] }[];
}

interface Source {
  url: string;
  module?: string;
  file?: string;
  outdated?: boolean;
  unmapped?: string;
  line: number;
  lines: number;
  text: string;
}

type Data =
  | State
  | Breakpoint
  | DomBreakpoint
  | Stack
  | Scopes
  | Properties
  | Evaluated
  | Scripts
  | Source
  | { stopped: boolean };
type Request = Record<string, unknown>;

/** The host answers a `wait` after this, so that no client takes a long one for a hang. */
const ONE_WAIT_MS = 5000;
/** How long a step or a pause request may take before the answer is that the app runs. */
const SETTLE_MS = 1000;

/** Sends a `debug` request; a `wait` goes on for `limit` ms, a step ends with the next pause. */
export async function follow(request: Request, send: (wire: Request) => Promise<Reply>, limit: number): Promise<Reply> {
  const { op, token, cmd, session, context } = request;
  if (op !== "wait") {
    const reply = await send(request);
    if (!reply.ok || (op !== "step" && op !== "pause")) return reply;
    limit = SETTLE_MS;
  }
  // Without one, a `wait` is for the first context that pauses.
  const of = context ?? (op === "wait" ? undefined : "main");
  const wait = { ...(token === undefined ? {} : { token }), cmd, session, context: of, op: "wait" };
  const end = Date.now() + limit;
  for (;;) {
    const left = Math.max(0, end - Date.now());
    const reply = await send({ ...wait, timeoutMs: Math.min(left, ONE_WAIT_MS) });
    if (!reply.ok || (reply.data as State).paused || Date.now() >= end) return reply;
  }
}

const OUTDATED = "the file was edited since this version was loaded";

function named({ url, module, file }: Pick<Place, "url" | "module" | "file">): string {
  // What a module inlines is in a file of its own.
  if (file && module && !`/${file}`.endsWith(`/${module}`)) return file;
  return module ?? url;
}

function at(place: Place | null): string {
  if (!place) return "native code";
  const { line, column, outdated, unmapped } = place;
  const note = unmapped ? `  in the code the app runs: ${unmapped}` : outdated ? `  ${OUTDATED}` : "";
  return `${named(place)}:${line}:${column}${note}`;
}

const titled = ({ context, label }: Pick<Context, "context" | "label">): string =>
  label ? `${context} (${label})` : context;

function value(v: Value): string {
  const number = v.object ? `  (${v.object})` : "";
  switch (v.type) {
    case "undefined":
    case "null":
      return v.type;
    case "string": {
      const cut = (v.size ?? 0) > (v.text ?? "").length;
      return JSON.stringify(v.text ?? "") + (cut ? `… (${v.size} characters)` : "");
    }
    case "bigint":
      return `${v.text}n`;
    case "function":
      return `function ${v.text ?? ""}${number}`;
    case "object": {
      const size = v.size === undefined ? "" : `[${v.size}]`;
      return `${v.class || "Object"}${size}${v.text ? `: ${v.text}` : ""}${number}`;
    }
    default:
      return v.text ?? v.type;
  }
}

const variable = (v: Variable): string =>
  `  ${v.name} = ${v.value ? value(v.value) : "not initialized yet"}${v.readOnly ? "  read-only" : ""}`;

function breakpoint(b: Breakpoint): string {
  const asked = `${b.url}:${b.line}${b.column ? `:${b.column}` : ""}`;
  return [
    `breakpoint ${b.breakpoint}  ${
      b.places.map((place) => at(place) + (place.context ? ` in ${place.context}` : "")).join(", ") ||
      `${asked}, ${b.note ?? "waiting for its script to load"}`
    }`,
    ...(b.condition ? [`  if ${b.condition}`] : []),
    ...(b.log ? [`  logs ${b.log}`] : []),
    ...(b.error ? [`  threw ${b.error}`] : []),
  ].join("\n");
}

function domBreakpoint({ breakpoint, node, label, on, note, waits }: DomBreakpoint): string {
  const at = waits ? label : `${label} (node ${node})`;
  return `breakpoint ${breakpoint}  ${on} of ${at}${note ? `, ${note}` : ""}`;
}

function state(s: State): string {
  const lines: string[] = [];
  const who = s.context === "main" ? "" : `${titled(s.contexts?.find((c) => c.context === s.context) ?? s)}: `;
  if (s.paused) {
    const { pause, reason, exception, code, dom, attribute } = s.paused;
    const why = s.paused.breakpoint ? `breakpoint ${s.paused.breakpoint}` : reason;
    if (dom)
      lines.push(`about to change: ${attribute ? `\`${attribute}\`` : dom.on} of ${dom.label} (node ${dom.node})`);
    lines.push(`${who}paused (${pause}, ${why}) in ${s.paused.function || "(anonymous)"} at ${at(s.paused.place)}`);
    if (code) lines.push(`    ${code}`);
    if (exception) lines.push(`exception: ${value(exception)}`);
  } else if (s.requested) lines.push(`${who}running; it pauses at the next statement that runs`);
  else lines.push(who + (s.attached ? "running" : "running, the debugger is off"));
  if (s.refused) lines.push(s.refused);
  for (const other of s.contexts?.filter((c) => c.context !== s.context) ?? []) {
    const { paused, unavailable } = other;
    lines.push(`also ${titled(other)}: ${unavailable ?? (paused ? `paused (${paused})` : "running")}`);
  }
  if (s.exceptions !== "none") lines.push(`stops at ${s.exceptions} exceptions`);
  lines.push(...s.breakpoints.map(breakpoint), ...(s.domBreakpoints ?? []).map(domBreakpoint));
  if (s.finished) {
    const { pause, command, reply } = s.finished;
    lines.push(`\`${command}\`, which led to pause ${pause}, finished: ${JSON.stringify(reply)}`);
  }
  return lines.join("\n");
}

function stack(s: Stack): string {
  const lines: string[] = [];
  let hidden = 0;
  const flush = () => {
    if (hidden) lines.push(`       ${hidden} of the runtime and packages`);
    hidden = 0;
  };
  for (const f of s.frames) {
    if (f.internal && f.frame !== s.selected) {
      hidden++;
      continue;
    }
    flush();
    const mark = f.frame === s.selected ? "*" : " ";
    lines.push(`${mark}${String(f.frame).padStart(4)}  ${f.function || "(anonymous)"}  ${at(f.place)}`);
  }
  flush();
  if (s.total > s.frames.length) lines.push(`${s.frames.length} of ${s.total} frames`);
  for (const f of s.awaiting ?? []) lines.push(`await  ${f.function || "(anonymous)"}  ${at(f.place)}`);
  return lines.join("\n");
}

function scopes(s: Scopes): string {
  const lines = [`this = ${value(s.this)}`];
  for (const scope of s.scopes) {
    const name = [scope.local ? "local" : "", scope.kind, scope.function].filter(Boolean).join(" ");
    lines.push(`${scope.scope}  ${name}${scope.object ? `  (${scope.object})` : ""}`);
    const variables = scope.variables ?? [];
    lines.push(...variables.map(variable));
    if ((scope.total ?? 0) > variables.length) lines.push(`  ${variables.length} of ${scope.total}`);
  }
  return lines.join("\n");
}

function properties(p: Properties): string {
  const lines = p.properties.map((property) => {
    const { getter, setter } = property;
    if (!getter && !setter) return property.value ? variable(property) : `  ${property.name} = computed by the engine`;
    const parts = [getter ? `get (${getter})` : "", setter ? `set (${setter})` : ""];
    return `  ${property.name}: ${parts.filter(Boolean).join(", ")}`;
  });
  if (p.total > p.properties.length) lines.push(`  ${p.properties.length} of ${p.total}`);
  if (p.prototype) lines.push(`prototype = ${value(p.prototype)}`);
  return lines.join("\n");
}

function source(s: Source): string {
  const width = String(s.lines).length;
  const lines = s.text.split("\n").map((line, i) => `${String(s.line + i).padStart(width)}  ${line}`);
  const note = s.unmapped ? `, the code the app runs: ${s.unmapped}` : s.outdated ? `, ${OUTDATED}` : "";
  return [`${named(s)}, ${s.lines} lines${note}`, ...lines].join("\n");
}

/** What a `debug` command answered, as text. */
export function render(data: unknown): string {
  const d = data as Data;
  if ("exceptions" in d) return state(d);
  if ("places" in d) return breakpoint(d);
  if ("on" in d) return domBreakpoint(d);
  if ("frames" in d) return stack(d);
  if ("this" in d) return scopes(d);
  if ("properties" in d) return properties(d);
  if ("result" in d) return `${d.threw ? "threw " : ""}${value(d.result)}`;
  if ("text" in d) return source(d);
  if ("scripts" in d)
    return d.scripts
      .filter((s) => !s.internal)
      .flatMap((s) => [
        `${String(s.script).padStart(5)}  ${s.module ?? s.url}  ${s.lines} lines`,
        ...(s.files ?? []).map((file) => `         ${file}`),
      ])
      .join("\n");
  return d.stopped ? "stopped" : "there was nothing to stop";
}
