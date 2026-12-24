import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { statSync } from "node:fs";
import { availableParallelism, constants, setPriority } from "node:os";
import { isRecord } from "./common/text";

export class ShaderCompilerError extends Error {}

/** Identifies the executable that must answer a request and populate its caches. */
export function compilerStamp(path: string): string {
  const stat = statSync(path, { bigint: true, throwIfNoEntry: false });
  if (!stat) throw new ShaderCompilerError(`no redslangc at ${path}`);
  return [path, stat.dev, stat.ino, stat.size, stat.mtimeNs, stat.ctimeNs].join("\0");
}

type Reply = Record<string, unknown>;

interface Job {
  compiler: string;
  stamp: string;
  name: string;
  frame: Buffer;
  resolve: (value: Reply) => void;
  reject: (error: Error) => void;
}

class Server {
  private readonly child: ChildProcessWithoutNullStreams;
  readonly names = new Set<string>();
  active: Job | undefined;
  private timer?: ReturnType<typeof setTimeout>;
  private stderr = "";
  private chunks: Buffer[] = [];
  private received = 0;
  private size = 0;

  constructor(
    private readonly pool: Pool,
    readonly compiler: string,
    readonly stamp: string,
    idle: boolean,
  ) {
    // A server inherits a snapshot of the environment. DXC is selected per request.
    const env = { ...process.env };
    delete env.REDSLANG_DXC;
    const child = spawn(compiler, ["--serve"], { env, windowsHide: true });
    this.child = child;
    if (idle && child.pid !== undefined) {
      try {
        setPriority(child.pid, constants.priority.PRIORITY_LOW);
      } catch {
        // The system can refuse a priority change.
      }
    }
    child.stderr.on("data", (chunk: Buffer) => {
      this.stderr = (this.stderr + chunk.toString()).slice(-4096);
    });
    child.stdout.on("data", (chunk: Buffer) => this.read(chunk));
    child.stdout.on("end", () => this.stop(this.received ? "truncated response" : "exited without a response"));
    child.on("close", (code) => this.stop(`exited with status ${code}`));
    for (const stream of [child, child.stdin, child.stdout, child.stderr]) {
      stream.on("error", (e: Error) => this.stop(e.message));
    }
  }

  send(job: Job) {
    clearTimeout(this.timer);
    this.active = job;
    if (job.name) {
      if (this.names.size >= 256) this.names.clear();
      this.names.add(job.name);
    }
    this.child.ref();
    this.child.stdin.write(job.frame);
  }

  private read(chunk: Buffer) {
    const job = this.active;
    if (!job) return this.stop("unexpected data between responses");
    this.chunks.push(chunk);
    this.received += chunk.length;
    if (this.received < 4) return;
    if (!this.size) {
      const first = this.chunks.length === 1 ? chunk : Buffer.concat(this.chunks);
      this.size = first.readUInt32LE(0) + 4;
    }
    if (this.received < this.size) return;
    if (this.received > this.size) return this.stop("unexpected data after the response");
    let reply: unknown;
    try {
      reply = JSON.parse(Buffer.concat(this.chunks, this.size).toString("utf8", 4));
    } catch {
      return this.stop("response is not JSON");
    }
    if (!isRecord(reply) || typeof reply.ok !== "boolean") return this.stop("invalid response");
    if (isRecord(reply.error)) {
      const message = String(reply.error.message);
      // A code 3 response can be the last thing Slang writes before exiting.
      if (reply.error.code !== 2) return this.stop(message);
      job.reject(new ShaderCompilerError(`${this.compiler}: ${message}`));
    } else {
      job.resolve(reply);
    }
    this.active = undefined;
    this.chunks = [];
    this.received = this.size = 0;
    this.stderr = "";
    this.child.unref();
    // Bun keeps the output pipes referenced independently of the process.
    for (const pipe of this.child.stdio) {
      if (pipe && "unref" in pipe && typeof pipe.unref === "function") pipe.unref();
    }
    this.timer = setTimeout(() => this.stop(), 60_000);
    this.timer.unref();
    this.pool.dispatch();
  }

  stop(reason?: string) {
    if (!this.pool.servers.delete(this)) return;
    clearTimeout(this.timer);
    const detail = this.stderr.trim();
    this.active?.reject(new ShaderCompilerError(`${this.compiler} --serve: ${reason}${detail ? ": " + detail : ""}`));
    this.child.stdin.end();
    if (reason !== undefined) {
      this.child.kill();
      this.pool.dispatch();
    }
  }
}

class Pool {
  readonly servers = new Set<Server>();
  private readonly queue: Job[] = [];

  constructor(
    private readonly limit: number,
    private readonly idle = false,
  ) {}

  run(job: Job) {
    this.queue.push(job);
    this.dispatch();
  }

  dispatch() {
    while (this.queue.length) {
      const free = [...this.servers].filter((s) => !s.active);
      if (!free.length && this.servers.size >= this.limit) return;
      // Keep later passes and edits on the process that has this shader's imports.
      const owner = (job: Job) => [...this.servers].find((s) => s.stamp === job.stamp && s.names.has(job.name));
      const next = this.queue.findIndex((job) => !owner(job)?.active);
      if (next < 0) return;
      const job = this.queue.splice(next, 1)[0]!;
      let server: Server | undefined;
      try {
        if (job.stamp !== compilerStamp(job.compiler))
          throw new Error("compiler changed while the request was queued, retry the build");
        for (const s of free) if (s.compiler === job.compiler && s.stamp !== job.stamp) s.stop();
        server = owner(job) ?? free.find((s) => s.stamp === job.stamp);
        if (!server) {
          if (this.servers.size >= this.limit) free[0]!.stop();
          server = new Server(this, job.compiler, job.stamp, this.idle);
          this.servers.add(server);
        }
        server.send(job);
      } catch (e) {
        server?.stop(String(e));
        job.reject(new ShaderCompilerError(`${job.compiler} --serve: ${String(e)}`));
      }
    }
  }
}

export const COMPILER_JOBS = Math.min(3, availableParallelism());
const foreground = new Pool(COMPILER_JOBS);
const background = new Pool(1, true);

export function requestCompiler(compiler: string, request: object, idle: boolean): Promise<Reply> {
  const name = "source-name" in request && typeof request["source-name"] === "string" ? request["source-name"] : "";
  const json = JSON.stringify({ dxc: process.env.REDSLANG_DXC, ...request });
  const frame = Buffer.allocUnsafe(4 + Buffer.byteLength(json));
  frame.writeUInt32LE(frame.length - 4);
  frame.write(json, 4);
  return new Promise((resolve, reject) => {
    (idle ? background : foreground).run({ compiler, stamp: compilerStamp(compiler), name, frame, resolve, reject });
  });
}
