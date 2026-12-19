import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { IncomingMessage, ServerResponse } from "node:http";
import { Socket } from "node:net";
import { join } from "node:path";
import { Writable } from "node:stream";
import type { Connect, Plugin, ServerHook } from "vite";

// The host reads app:// files synchronously. Snapshot static GETs without opening a listening port.
async function request(middleware: Connect.Server, url: string): Promise<Buffer | undefined> {
  const socket = new Socket();
  const req = new IncomingMessage(socket);
  req.method = "GET";
  req.url = url;
  req.headers.host = "localhost";
  const res = new ServerResponse(req);
  const chunks: Buffer[] = [];
  const body = new Writable({
    write(chunk: Buffer, _encoding, done) {
      chunks.push(Buffer.from(chunk));
      done();
    },
  });
  Object.assign(res, { write: body.write.bind(body), end: body.end.bind(body) });
  const pending = Promise.withResolvers<Buffer | undefined>();
  const timer = setTimeout(() => pending.reject(new Error(`Vite middleware timed out serving ${url}`)), 5000);
  body.once("finish", () => pending.resolve(res.statusCode === 200 ? Buffer.concat(chunks) : undefined));
  body.once("error", pending.reject);
  try {
    middleware(req, res, (error?: unknown) => (error ? pending.reject(error) : pending.resolve(undefined)));
    return await pending.promise;
  } finally {
    clearTimeout(timer);
    socket.destroy();
  }
}

function staticUrls(files: string[]) {
  const urls = new Set<string>();
  for (const file of files) {
    const source = readFileSync(file, "utf8");
    for (const match of source.matchAll(/\b(?:fetch|new\s+URL)\s*\(\s*(['"`])([^'"`$\n]+)\1/g)) {
      const path = match[2]!;
      if (/^(?:[a-z][\w+.-]*:|\/\/|[?#])/i.test(path)) continue;
      const url = new URL(path, "app://redjs/");
      urls.add(url.pathname + url.search);
    }
  }
  return urls;
}

export async function devViteAssets(
  root: string,
  entry: string,
  dist: string,
  files: string[],
  previous: Map<string, string>,
  advise: (line: string) => void,
) {
  const out = join(dist, "vite");
  const child = Bun.spawn(
    [
      process.execPath,
      join(import.meta.dir, "../prod.ts"),
      entry,
      join(out, "app.js"),
      "--app-root=" + root,
      "--no-minify",
      "--dev-assets",
    ],
    {
      cwd: root,
      stdin: Buffer.from(JSON.stringify([...staticUrls(files)])),
      stdout: "pipe",
      stderr: "pipe",
      windowsHide: true,
    },
  );
  const [status, stdout, stderr] = await Promise.all([
    child.exited,
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);
  if (status !== 0) throw new Error(stdout + stderr);
  const { files: outputs, rebuild, failures } = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as DevAssets;
  const assets = new Map(outputs.map(({ key, path }) => [key, path]));
  for (const { key, message } of failures) {
    advise(message);
    const old = previous.get(key);
    if (old) assets.set(key, old);
  }
  return { assets, rebuild };
}

export interface DevAssets {
  files: { key: string; path: string }[];
  rebuild: boolean;
  failures: { key: string; message: string }[];
}

export async function inspectMiddleware(
  vite: typeof import("vite"),
  root: string,
  configFile: string,
  staging: string,
  snapshot?: { out: string; urls: string[]; assets: DevAssets },
) {
  const { collectPlugins, frameworkPlugin } = await import("./plugin");
  const names = new Set<string>();
  const layers: Connect.ServerStackItem[] = [];
  const config = await vite.loadConfigFromFile({ command: "serve", mode: "development" }, configFile, root);
  const plugins: Plugin[] = [];
  await collectPlugins(config?.config.plugins ?? [], plugins);

  function observe(plugin: Plugin): Plugin {
    const hook = plugin.configureServer;
    if (!hook || plugin.apply === "build" || frameworkPlugin(plugin)) return plugin;
    const run = typeof hook === "function" ? hook : hook.handler;
    const handler: ServerHook = async function (server) {
      const stack = server.middlewares.stack;
      const record = (start: number) => {
        if (stack.length <= start) return;
        layers.push(...stack.slice(start));
        names.add(plugin.name);
      };
      const start = stack.length;
      const post = await run.call(this, server);
      record(start);
      if (!post) return;
      return () => {
        const before = stack.length;
        post();
        record(before);
      };
    };
    return { ...plugin, configureServer: typeof hook === "function" ? handler : { ...hook, handler } };
  }
  if (!plugins.some((plugin) => plugin.configureServer && plugin.apply !== "build" && !frameworkPlugin(plugin)))
    return names;
  const server = await vite.createServer({
    ...config?.config,
    configFile: false,
    root,
    appType: "custom",
    build: { outDir: staging, write: false },
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: plugins.map(observe),
  });
  try {
    if (!snapshot || !layers.length) return names;
    // Keep only the plugin layers. Vite's own file server would expose application sources.
    server.middlewares.stack.splice(0, server.middlewares.stack.length, ...layers);
    const { assets, out, urls } = snapshot;
    const known = new Set(assets.files.map((file) => file.key));
    for (const url of urls) {
      let key = url.split("?")[0]!.slice(1);
      try {
        key = decodeURIComponent(key);
        if (!key || known.has(key)) continue;
        const bytes = await request(server.middlewares, url);
        if (!bytes) continue;
        const dir = join(out, "vite-assets");
        mkdirSync(dir, { recursive: true });
        const file = join(dir, createHash("sha256").update(bytes).digest("hex"));
        writeFileSync(file, bytes);
        assets.files.push({ key, path: file });
        known.add(key);
      } catch (error) {
        assets.failures.push({ key, message: `Vite middleware failed for ${url}: ${String(error)}` });
      }
    }
    return names;
  } finally {
    await server.close();
  }
}
