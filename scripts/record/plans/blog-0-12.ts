// Stills of apps/blog-0-12 for the 0.12 post. Run with --shots; the stills go to docs/src/assets/blog-0-12.
// The scene traces with ray queries: the host runs it at shader model 6.5 with the DXC redslangc brought,
// as `sk dev` does, and from the release build of sk-app when there is one.
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { resolveCompiler } from "../../../packages/cli/effects/redslangc";
import { REPO, TARGET, type SkApp } from "../../../packages/test/src/index";
import type { AppPlans, Clip, Prepared } from "../record";

/** The app with the DXC beside redslangc, on the release host when it is built. */
export async function prepareTracer(): Promise<Prepared> {
  const release = join(REPO, "target", TARGET, "release", "sk-app.exe");
  if (existsSync(release)) process.env.SK_TEST_HOST ??= release;
  const dxc = join(dirname((await resolveCompiler()).path), "dxcompiler.dll");
  return { app: "blog-0-12", env: { SK_DXCOMPILER: dxc }, dispose() {} };
}

/** Sets the page's state once it is up: `__shots` appears when the tracer has started. */
export async function setScene(app: SkApp, state: Record<string, unknown>): Promise<void> {
  for (let i = 0; i < 100; i++) {
    if (String(await app.eval(`typeof __shots`)) === "object") {
      await app.eval(`__shots.set(${JSON.stringify(state)})`);
      return;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("the tracer did not start; see the host log");
}

function still(state: Record<string, unknown>): Clip {
  return { poster: 0, settle: 7000, show: (app) => setScene(app, state), plan: async () => ({ start: 0, end: 0 }) };
}

export const plans: AppPlans = {
  app: "blog-0-12",
  group: "",
  window: [1184, 704],
  prepare: prepareTracer,
  clips: {
    "ray-tracing": still({ view: "traced", split: 0.5, moving: false }),
    "ray-tracing-split": still({ view: "split", split: 0.5, moving: false }),
  },
};
