import type { LogEntry, SkApp } from "../src/index";

export interface InspectorFrame {
  function: string | null;
  at: string;
  internal: boolean;
  /** What the editor is opened with. */
  url: string | null;
}

export interface HeapGroup {
  name: string;
  count: number;
  size: number;
  retained: number;
  change?: { added: number; removed: number; addedSize: number; removedSize: number };
}

export interface InspectorState {
  panel: string;
  window: number;
  selected: number | null;
  path: number[];
  protocol: number;
  pid: number;
  rows: { id: number; label: string; text: string; kind: string; depth: number }[];
  settings: { open: boolean; internal: boolean; awake: boolean; awakeHolds: string[] | null };
  perf: { live: boolean; frames: number; spans: number; view: [number, number] | null };
  recording: {
    file: string | null;
    samples: number;
    saving: boolean;
    loading: boolean;
    failed: boolean | null;
    notice: string | null;
  };
  heap: {
    open: boolean;
    unavailable: string | null;
    busy: boolean;
    shots: {
      source: string;
      pauseMs: number;
      objects: number;
      size: number;
      detached: number;
    }[];
    current: number;
    base: number | null;
    groups: HeapGroup[];
    objects: { node: number; name: string; size: number; retained: number }[];
    total: number;
    selected: number | null;
    /** Each way to the selected object, such as `Window.cache[3]`. */
    paths: string[];
  };
  network: number[];
  samples: number;
  errors: (string | null)[];
  source: string;
  objects: string[];
  tools: {
    section: string;
    detail: number | null;
    tab: string;
    media: Record<string, string>;
    data: {
      sources?: string[];
      net_detail?: { entry: { url: string }; response?: { body?: { data?: string } } };
      trace?: { recording: boolean };
      frames?: { frames: { id: number; spanCount: number; durationMs: number; marks?: string[] }[] };
      frame?: { spans: unknown[] };
      mem?: { supported?: boolean; gc?: unknown; process?: unknown };
      allocations?: { recording: boolean; available: boolean; rows: unknown[] };
      local?: { entries: { key: string; value: string }[] };
      session?: { entries: { key: string; value: string }[] };
      indexeddb?: { databases: { name: string }[] };
      schema?: { stores: { name: string }[] };
      records?: { records: { value: { preview: string } }[] };
      power?: { holds: unknown[] };
      node?: { id: number; overridden: boolean };
      screenshot?: { path: string };
      effects?: { nodes: unknown[] };
      permissions?: { states: unknown[] };
      dialog?: unknown[] | { unavailable: string };
      shaders?: { bindings: { binding: number; fields: { name: string; value: number[] }[] }[] }[];
    };
  };
  lines: LogEntry[];
  console: {
    timestamps: boolean;
    preserve: boolean;
    editor: string;
    /** By seq, for lines with a group, a stack or a table. */
    lines: Record<string, { open?: boolean; stack?: InspectorFrame[]; caller?: InspectorFrame[]; rows?: string[] }>;
  };
  traffic: {
    archive: { name: string; requests: number; cut: string[] } | null;
    blocking: boolean;
    notice: string | null;
    conditions: { preset: string; latency: number; blocked: string[] } | null;
    frame: number | null;
    frames: { n: number; sent: boolean; size: number; text: string }[];
  };
  popovers: string[];
  items: string[];
  search: boolean;
  matches: number[];
  drawer: boolean;
  disabled: boolean;
  pick: boolean;
  theme: string;
  frame: number;
  input: string;
  timing: { connected: number; treeReceived: number; treePaint: number };
  side: string;
  styleHeights: number[];
  scroll: Record<string, { x: number; y: number; maxY: number }>;
  selection: string;
  styles: { id: number; css: Record<string, string> } | null;
  rules: {
    id: number;
    rules: { selector: string; order: number; declarations: { property: string; disabled?: boolean }[] }[];
  } | null;
  components: {
    framework: string | null;
    /** `[id, name, root element ids]` in tree order. */
    names: [number, string, number[]][];
    selected: number | null;
    pinia: boolean;
    store: string | null;
    detail: {
      id: number;
      name: string;
      framework: string;
      file: string | null;
      stores: string[];
      notes: number;
      events: string[];
      sections: { id: string; values: Record<string, string> }[];
    } | null;
    /** Store id to `section.key` previews. */
    stores: Record<string, Record<string, string>> | null;
  };
  issues:
    | {
        id: string;
        kind: string;
        code: string | null;
        property: string | null;
        file: string | null;
        line: number | null;
        nodes: number[];
      }[]
    | null;
  edit: { undo: number; forced: Record<string, string[]>; hov: boolean; cls: boolean; context: string[] };
  emulation: {
    width: number;
    height: number;
    dpr?: number;
    displayDpr?: number;
    cpu: number;
    media: Record<string, string>;
  } | null;
  confirm: { title: string; request: Record<string, unknown>; may: boolean } | null;
  rendering:
    (Record<"paint" | "shifts" | "layers" | "hits" | "meter", boolean> & { fps?: number; frameMs?: number }) | null;
  sources: {
    /** The app can be debugged. */
    available: boolean;
    on: boolean;
    exceptions: string;
    files: string[];
    open: {
      file: string;
      path: string | null;
      lines: number;
      running: boolean;
      outdated: boolean;
      shown: boolean;
    } | null;
    /** The open file is compiled code whose symbols folder a person can name. */
    lacksSymbols: boolean;
    error: string | null;
    /** What the rest is about: `main`, a worker or an isolate. */
    context: string;
    contexts: { context: string; name: string; paused: boolean; unavailable: string | null }[];
    /** The highlighted line. */
    marked: number | null;
    breakpoints: {
      url: string;
      line: number;
      on: boolean;
      condition?: string;
      log?: string;
      /** The line it stops in. */
      shown: number;
      set: boolean;
      problem: string | null;
    }[];
    /** Breakpoints at elements. */
    elements: {
      node: number;
      selector: string | null;
      on: string;
      label: string;
      active: boolean;
      set: boolean;
      problem: string | null;
    }[];
    /** Why the app cannot be debugged. */
    unavailable: string | null;
    /** Why the last pause did not begin. */
    refusal: string | null;
    paused: { pause: number; reason: string; function: string; at: SourceLine | null } | null;
    frames: { frame: number; function: string; at: SourceLine | null; internal: boolean }[];
    selected: number | null;
    awaiting: { function: string; at: SourceLine | null }[];
    /** The scopes as they are drawn: scopes, variables and the properties of open objects. */
    values: SourceValue[];
    /** The line a link led to. */
    found: number | null;
    folded: string[];
    watches: { expression: string; error: string | null; values: SourceValue[] }[];
  };
}

interface SourceValue {
  path: string;
  name: string;
  text: string;
  object: string | null;
}

interface SourceLine {
  file: string;
  line: number;
}

export function controls(app: Pick<SkApp, "send">) {
  const state = (): Promise<InspectorState> => app.send("ui-state");
  const action = (action: string, args: Record<string, unknown> = {}): Promise<InspectorState> =>
    app.send("ui-action", { action, ...args });
  const wait = async (condition: (s: InspectorState) => boolean) => {
    const until = Date.now() + 15000;
    for (;;) {
      const current = await state();
      if (condition(current)) return current;
      if (Date.now() > until)
        throw new Error(`Inspector timeout for ${condition}: ${JSON.stringify(current).slice(0, 1000)}`);
      await Bun.sleep(50);
    }
  };
  return {
    state,
    action,
    wait,
    key: (key: string) => action("key", { key }),
    type: (text: string) => action("type", { text }),
    palette: (name: string) => action("palette", { name }),
  };
}
