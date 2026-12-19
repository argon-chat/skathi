import type { SkApp } from "../src/index";

export interface InspectorState {
  panel: string;
  window: number;
  selected: number | null;
  path: number[];
  protocol: number;
  pid: number;
  rows: { id: number; label: string; text: string }[];
  lines: { text: string; kind: string; styles?: { css: string }[] }[];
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
  styles: { id: number; css: Record<string, string> } | null;
  rules: {
    id: number;
    rules: { selector: string; order: number; declarations: { property: string; disabled?: boolean }[] }[];
  } | null;
}

export function controls(app: SkApp) {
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
