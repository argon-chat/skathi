// A separate CLI process must finish with its compiler servers still warm.
import { strict as assert } from "node:assert";
import { utimesSync } from "node:fs";
import { availableParallelism } from "node:os";
import { resolveCompiler, runCompiler } from "../effects/redslangc";

const compiler = process.argv[2]!;
process.env.SK_REDSLANGC = compiler;
await assert.rejects(resolveCompiler(), /too old.*0\.10\.0.*SK_REDSLANGC/);

const ask = async (data: object = {}, idle = false) =>
  (await runCompiler(compiler, { "source-name": "test.slang", ...data }, idle)).json;
const a = await ask();
assert.notEqual(a.pid, (await ask({}, true)).pid);
process.env.REDSLANG_DXC = "new path";
const b = await ask();
assert.equal(a.pid, b.pid);
assert.equal(b.dxc, "new path");
await assert.rejects(ask({ fail: 2 }), /test failure/);
assert.equal((await ask()).pid, a.pid);
await assert.rejects(ask({ fail: 3 }), /test failure/);
assert.notEqual((await ask()).pid, a.pid);
await assert.rejects(ask({ truncate: true }), /truncated/);

const ids = Array.from({ length: 12 }, (_, i) => i + "☃".repeat(4096));
const batch = () => ids.map((id, i) => ask({ id, "source-name": i + ".slang" }));
const [crashed, ...settled] = await Promise.allSettled([ask({ crash: true }), ...batch()]);
assert.equal(crashed.status, "rejected");
const replies = settled.map((r) => {
  assert.equal(r.status, "fulfilled");
  return r.value;
});
assert.deepEqual(
  replies.map((r) => r.id),
  ids,
);
const pids = replies.map((r) => r.pid);
assert.equal(new Set(pids).size, Math.min(3, availableParallelism()));
assert.deepEqual(
  (await Promise.all(batch())).map((r) => r.pid),
  pids,
);
const codegen = () => runCompiler(compiler, { codegen: {} });
const idle = (await ask({}, true)).pid;
const normal = (await codegen()).json.pid;
const time = new Date(Date.now() - 60_000);
utimesSync(compiler, time, time);
assert.notEqual((await codegen()).json.pid, normal);
assert.notEqual((await ask({}, true)).pid, idle);
console.log("done");
