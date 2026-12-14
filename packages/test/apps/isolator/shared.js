// Shared pool checks, run at each level by the isolator spec and by sk-app's own tests. Each takes
// { create, SharedPool, gc } and throws on a failed expectation.
globalThis.sharedPools = (() => {
  const check = (ok, what) => {
    if (!ok) throw new Error(what);
  };
  const same = (actual, expected, what) =>
    check(
      JSON.stringify(actual) === JSON.stringify(expected),
      `${what}: ${JSON.stringify(actual)} !== ${JSON.stringify(expected)}`,
    );
  const tick = (ms = 0) => new Promise((done) => setTimeout(done, ms));
  const settled = (p) =>
    p.then(
      (v) => ["ok", v],
      (e) => ["error", e?.name, typeof e?.code === "string" ? e.code : null],
    );
  const rejectsWith = (p, reason) =>
    p.then(
      () => false,
      (e) => e === reason,
    );
  const pattern = (round, i) => (round * 7 + i * 13) & 0xff;

  const PLUGIN = `
import frames from "shared:frames";
export let looping = false;
async function loop() {
  looping = true;
  for await (const slot of frames) {
    const pixels = new Uint8Array(slot.bytes, 0, slot.byteLength);
    for (let i = 0; i < pixels.length; i++) pixels[i] ^= 0xff;
    slot.send(slot.byteLength, slot.tag);
  }
  looping = false;
}
void loop().catch((e) => console.error(e));
export async function produce(rounds) {
  for (let r = 0; r < rounds; r++) {
    const slot = await frames.acquire();
    const len = 1 + ((r * 37) % slot.bytes.byteLength);
    const v = new Uint8Array(slot.bytes, 0, len);
    for (let i = 0; i < len; i++) v[i] = (r * 7 + i * 13) & 0xff;
    slot.send(len, r);
  }
  return rounds;
}
`;

  async function pipeline({ create, SharedPool }, slotSize = 4096) {
    const frames = new SharedPool({ slots: 3, slotSize });
    const pass = new SharedPool({ slots: 3, slotSize });
    const isolate = await create({ shared: { frames } });
    isolate.define("plugin:main", PLUGIN);
    const main = await isolate.import("plugin:main");
    return { frames, pass, isolate, main };
  }

  return {
    PLUGIN,

    /** 1,000 round trips each way, every byte checked, the app's requests answered in place. */
    async roundTrips(api) {
      const { frames, isolate, main } = await pipeline(api);
      try {
        check(await main.get("looping"), "the plugin's loop runs once import() resolves");
        for (let r = 0; r < 1000; r++) {
          const slot = await frames.acquire();
          same(slot.bytes.byteLength, 4096, "slot.bytes covers the slot");
          const len = (r * 37) % 4097;
          const v = new Uint8Array(slot.bytes, 0, len);
          for (let i = 0; i < len; i++) v[i] = pattern(r, i);
          slot.send(len, r);
          const done = await frames.receive();
          same([done.index, done.byteLength, done.tag], [slot.index, len, r], `round ${r} slot`);
          const back = new Uint8Array(done.bytes, 0, done.byteLength);
          for (let i = 0; i < len; i++) if (back[i] !== (pattern(r, i) ^ 0xff)) throw new Error(`round ${r} byte ${i}`);
          done.release();
        }
        const received = (async () => {
          for (let r = 0; r < 1000; r++) {
            const slot = await frames.receive();
            const len = 1 + ((r * 37) % 4096);
            same([slot.byteLength, slot.tag], [len, r], `produced ${r}`);
            const v = new Uint8Array(slot.bytes, 0, len);
            for (let i = 0; i < len; i++) if (v[i] !== pattern(r, i)) throw new Error(`produced ${r} byte ${i}`);
            slot.release();
          }
        })();
        same(await main.call("produce", 1000), 1000, "the isolate produced");
        await received;
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** send() and release() leave the sender's buffer and every view of it empty, on both sides. */
    async detach({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 2, slotSize: 64 });
      const isolate = await create({ shared: { frames } });
      try {
        const views = (slot) => {
          const b = slot.bytes;
          const u = new Uint8Array(b);
          const d = new DataView(b);
          const s = u.subarray(1, 5);
          u.fill(3);
          return () => [
            b.byteLength,
            u.byteLength,
            s.length,
            (() => {
              try {
                return d.getUint8(0);
              } catch (e) {
                return e.name;
              }
            })(),
            slot.bytes.byteLength,
          ];
        };
        const sent = await frames.acquire();
        const afterSend = views(sent);
        sent.send(4, 1);
        same(afterSend(), [0, 0, 0, "TypeError", 0], "after send");
        same(
          await settled(Promise.resolve().then(() => sent.send())),
          ["error", "InvalidStateError", null],
          "a second send",
        );
        same(
          await settled(Promise.resolve().then(() => sent.release())),
          ["error", "InvalidStateError", null],
          "a release after send",
        );
        const kept = await frames.acquire();
        const afterRelease = views(kept);
        kept.release();
        same(afterRelease(), [0, 0, 0, "TypeError", 0], "after release");
        isolate.define(
          "plugin:views",
          `import frames from "shared:frames";
          export async function check() {
            const slot = await frames.receive();
            const b = slot.bytes, u = new Uint8Array(b), d = new DataView(b), s = u.subarray(1, 5);
            const before = [slot.byteLength, slot.tag, u[0]];
            slot.release();
            let read; try { read = d.getUint8(0) } catch (e) { read = e.name }
            return [before, b.byteLength, u.byteLength, s.length, read];
          }`,
        );
        const plugin = await isolate.import("plugin:views");
        same(await plugin.call("check"), [[4, 1, 3], 0, 0, 0, "TypeError"], "the isolate's views");
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** acquire() waits without blocking timers; an aborted one takes no slot, also in the same turn. */
    async waiting({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 2, slotSize: 16 });
      const isolate = await create({ shared: { frames } });
      try {
        const a = await frames.acquire();
        const b = await frames.acquire();
        let fired = false;
        setTimeout(() => (fired = true), 5);
        let resolved = false;
        const waiting = frames.acquire().then((s) => ((resolved = true), s));
        await tick(40);
        same([fired, resolved], [true, false], "a timer fires while acquire() waits");
        const early = new AbortController();
        const stop = new Error("stop");
        const aborted = rejectsWith(frames.acquire({ signal: early.signal }), stop);
        early.abort(stop);
        check(await aborted, "an aborted acquire rejects with the reason");
        a.release();
        const c = await waiting;
        same(c.index, a.index, "the waiting acquire got the released slot");
        const late = new AbortController();
        const lateReason = new Error("late");
        const lost = rejectsWith(frames.acquire({ signal: late.signal }), lateReason);
        b.release();
        late.abort(lateReason);
        check(await lost, "aborted in the turn its slot was granted");
        const d = await Promise.race([frames.acquire(), tick(500).then(() => "waited")]);
        same(d.index, b.index, "the slot granted in that turn went back to the free list");
        const already = new Error("already");
        check(await rejectsWith(frames.acquire({ signal: AbortSignal.abort(already) }), already), "an aborted signal");
        c.release();
        d.release();
        const sync = new AbortController();
        const syncReason = new Error("sync");
        sync.signal.addEventListener = function (...args) {
          sync.abort(syncReason);
          return EventTarget.prototype.addEventListener.apply(this, args);
        };
        check(
          await rejectsWith(frames.acquire({ signal: sync.signal }), syncReason),
          "aborted while acquire() adds its listener",
        );
        const refusing = new AbortController();
        refusing.signal.addEventListener = () => {
          throw new RangeError("no listeners");
        };
        same(
          await settled(Promise.resolve().then(() => frames.acquire({ signal: refusing.signal }))),
          ["error", "RangeError", null],
          "a signal that refuses the listener",
        );
        const free = await Promise.race([
          Promise.all([frames.acquire(), frames.acquire()]),
          tick(500).then(() => null),
        ]);
        check(free, "neither of those took a slot");
        for (const s of free) s.release();
        isolate.define(
          "plugin:wait",
          `import frames from "shared:frames";
          export async function hold() {
            const held = [await frames.acquire(), await frames.acquire()];
            let fired = false; setTimeout(() => fired = true, 5);
            const ctl = new AbortController();
            const stop = new Error("stop");
            const gone = frames.acquire({ signal: ctl.signal }).then(() => false, e => e === stop);
            const later = frames.acquire();
            await new Promise(r => setTimeout(r, 40));
            const waited = fired;
            ctl.abort(stop);
            held[0].release();
            const next = await later;
            const result = [waited, await gone, next.index === held[0].index];
            next.release(); held[1].release();
            return result;
          }`,
        );
        const plugin = await isolate.import("plugin:wait");
        same(await plugin.call("hold"), [true, true, true], "the isolate's acquire waits and aborts");
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** A receive aborted after its slot was granted passes it on: the others still get slots in send order. */
    async receiveOrder({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 4, slotSize: 16 });
      const isolate = await create({ shared: { frames } });
      try {
        isolate.define(
          "plugin:order",
          `import frames from "shared:frames";
          export async function send() {
            for (let tag = 1; tag <= 2; tag++) (await frames.acquire()).send(0, tag);
          }
          export async function receive() {
            const ctl = new AbortController();
            const first = frames.receive({ signal: ctl.signal }).then(() => "got", e => e.name);
            const second = frames.receive();
            ctl.abort();
            const next = await second;
            const after = await frames.receive();
            const tags = [await first, next.tag, after.tag];
            next.release(); after.release();
            return tags;
          }`,
        );
        const plugin = await isolate.import("plugin:order");
        await plugin.call("send");
        await tick(20);
        const ctl = new AbortController();
        const first = settled(frames.receive({ signal: ctl.signal }));
        const second = frames.receive();
        ctl.abort();
        const next = await second;
        const after = await frames.receive();
        same([(await first)[1], next.tag, after.tag], ["AbortError", 1, 2], "the app's receives");
        for (let tag = 1; tag <= 2; tag++) (await frames.acquire()).send(0, tag);
        next.release();
        after.release();
        same(await plugin.call("receive"), ["AbortError", 1, 2], "the isolate's receives");
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** The isolate ends while it holds slots: pending calls reject, the app's slot keeps its bytes. */
    async exit({ create, SharedPool }, how = "terminate") {
      const frames = new SharedPool({ slots: 3, slotSize: 4096 });
      const isolate = await create({ shared: { frames } });
      isolate.define(
        "plugin:hold",
        `import frames from "shared:frames";
        export async function hold(n) { globalThis.held = []; for (let k = 0; k < n; k++) held.push(await frames.receive()); return n; }
        export function crash() { close(); }`,
      );
      const plugin = await isolate.import("plugin:hold");
      const mine = await frames.acquire();
      new Uint8Array(mine.bytes).fill(9);
      for (let k = 0; k < 2; k++) (await frames.acquire()).send(16, k);
      same(await plugin.call("hold", 2), 2, "the isolate holds two slots");
      const receiving = settled(frames.receive());
      const acquiring = settled(frames.acquire());
      if (how === "close") await plugin.call("crash").catch(() => {});
      else await isolate.terminate();
      const reason = (await isolate.exited).reason;
      same(await receiving, ["error", "IsolateError", reason], "a pending receive rejects with the exit");
      same(await acquiring, ["error", "IsolateError", reason], "a pending acquire rejects with the exit");
      check(
        new Uint8Array(mine.bytes).every((b) => b === 9),
        "the app's slot keeps its bytes",
      );
      const back = [await frames.acquire(), await frames.acquire()];
      same(
        back.map((s) => s.index).sort(),
        [0, 1, 2].filter((i) => i !== mine.index),
        "the isolate's slots came back",
      );
      same(await settled(frames.receive()), ["error", "IsolateError", reason], "receive after the exit");
      same(
        await settled(Promise.resolve().then(() => back[0].send())),
        ["error", "IsolateError", reason],
        "send after the exit",
      );
      for (const s of back) s.release();
      frames.close();
      same(await settled(frames.acquire()), ["error", "InvalidStateError", null], "acquire after close()");
      same(new Uint8Array(mine.bytes)[0], 9, "the app keeps the slot it holds over close()");
      mine.release();
      return reason;
    },

    /** close() ends the pool on both sides; its memory goes once nothing holds a slot. */
    async close({ create, SharedPool }) {
      const side = new SharedPool({ slots: 1, slotSize: 4096 });
      const [a, b] = [new AbortController(), new AbortController()];
      a.signal.removeEventListener = function (...args) {
        b.abort();
        return EventTarget.prototype.removeEventListener.apply(this, args);
      };
      const first = settled(side.receive({ signal: a.signal }));
      const second = settled(side.receive({ signal: b.signal }));
      side.close();
      same(
        await first,
        ["error", "InvalidStateError", null],
        "a waiter whose signal runs script as close() rejects it",
      );
      same(await second, ["error", "AbortError", null], "the waiter that script aborted meanwhile");

      const frames = new SharedPool({ slots: 3, slotSize: 4096 });
      const isolate = await create({ shared: { frames } });
      try {
        isolate.define(
          "plugin:close",
          `import frames from "shared:frames";
          export async function start() {
            globalThis.held = await frames.receive();
            globalThis.view = new Uint8Array(held.bytes);
            globalThis.waiting = frames.acquire().then(() => "got", e => e.name);
            globalThis.loop = (async () => { for await (const s of frames) s.release(); return "done" })();
          }
          export async function after() {
            return [await waiting, await loop, view.byteLength, held.bytes.byteLength];
          }`,
        );
        const plugin = await isolate.import("plugin:close");
        const slots = [await frames.acquire(), await frames.acquire(), await frames.acquire()];
        const started = plugin.call("start");
        slots[0].send(8, 1);
        await started;
        same((await isolate.memory()).shared, 3 * 4096, "memory().shared while open");
        const waiting = settled(frames.receive());
        frames.close();
        same(await waiting, ["error", "InvalidStateError", null], "the app's waiter");
        same(await plugin.call("after"), ["InvalidStateError", "done", 0, 0], "the isolate's waiters and leases");
        same(new Uint8Array(slots[1].bytes).length, 4096, "the app keeps its slots after close()");
        slots[1].release();
        await tick(20);
        same((await isolate.memory()).shared, 3 * 4096, "mapped while the app holds a slot");
        slots[2].release();
        await tick(20);
        same((await isolate.memory()).shared, 0, "memory().shared after the last slot");
        frames.close();
        return true;
      } finally {
        await isolate.terminate();
      }
    },

    /** A slot is never cloned or transferred; a pool is granted once and within limits.shared. */
    async grants({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 2, slotSize: 4096 });
      const isolate = await create({ shared: { frames } });
      try {
        const slot = await frames.acquire();
        const name = (f) => {
          try {
            f();
            return "ok";
          } catch (e) {
            return e.name;
          }
        };
        same(
          [
            name(() => structuredClone(slot)),
            name(() => isolate.postMessage(slot)),
            name(() => isolate.postMessage(0, [slot.bytes])),
            name(() => new MessageChannel().port1.postMessage(0, [slot.bytes])),
            name(() => structuredClone(0, { transfer: [new Uint8Array(slot.bytes).buffer] })),
            name(() => structuredClone(frames)),
          ],
          ["DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError"],
          "slots and pools stay put",
        );
        same(slot.bytes.byteLength, 4096, "a refused transfer leaves the slot's bytes");
        const other = await frames.acquire();
        same(
          name(() => other.send({ valueOf: () => (other.release(), 1) })),
          "InvalidStateError",
          "a send whose length releases the slot",
        );
        (await frames.acquire()).release();
        const copy = slot.bytes.transfer();
        same([copy.byteLength, slot.bytes.byteLength], [4096, 4096], "transfer() copies");
        slot.release();
        const again = await settled(create({ shared: { frames } }));
        check(again[0] === "error" && again[2] === "denied", "a second grant is refused");
        const twice = new SharedPool({ slots: 1, slotSize: 1 });
        const named = await settled(create({ shared: { a: twice, b: twice } }));
        check(named[0] === "error" && named[2] === "denied", "one pool under two names is refused");
        const big = new SharedPool({ slots: 3, slotSize: 48 << 20 });
        const over = await create({ shared: { big } }).then(
          () => "",
          (e) => e.code,
        );
        same(over, "denied", "pools over the default limits.shared");
        const raised = await create({
          shared: { big },
          limits: { shared: 160 << 20 },
        });
        same((await raised.memory()).shared, 3 * (48 << 20), "a raised limits.shared");
        await raised.terminate();
        big.close();
        const max = await create({
          shared: {},
          limits: { shared: 2 ** 31 },
        }).then(
          () => "",
          (e) => e.code,
        );
        same(max, "denied", "limits.shared has a maximum");
        let range = "";
        try {
          new SharedPool({ slots: 2000, slotSize: 1 });
        } catch (e) {
          range = e.name;
        }
        same(range, "RangeError", "slots per pool are capped");
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** Script that runs while create() reads its options can neither grant a pool twice nor close it. */
    async reentrant({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 1, slotSize: 4096 });
      let inner;
      // create() reads limits.memory after the pools; a getter on the options themselves would run
      // in the spread of a wrapper before create() starts.
      const outer = await create({
        shared: { frames },
        limits: {
          get memory() {
            inner = settled(create({ shared: { frames } }));
            return undefined;
          },
        },
      });
      try {
        same(await inner, ["error", "IsolateError", "denied"], "a create() from a getter of the options");
        same((await outer.memory()).shared, 4096, "the pool is the outer isolate's");
        const closing = new SharedPool({ slots: 1, slotSize: 4096 });
        const closed = await settled(
          create({
            shared: { closing },
            limits: {
              get memory() {
                closing.close();
                return undefined;
              },
            },
          }),
        );
        same(closed, ["error", "IsolateError", "denied"], "a pool closed by a getter of the options");
        const again = new SharedPool({ slots: 1, slotSize: 4096 });
        const failed = await settled(create({ shared: { again }, wasm: "no" }));
        same(failed[0], "error", "options that fail after the pools");
        const granted = await create({ shared: { again } });
        same((await granted.memory()).shared, 4096, "a pool from a failed create() is free again");
        await granted.terminate();
        again.close();
        return true;
      } finally {
        await outer.terminate();
        frames.close();
      }
    },

    /** A slot whose lease is collected unreleased goes back to the free list. */
    async collected({ SharedPool, gc }) {
      const frames = new SharedPool({ slots: 1, slotSize: 4096 });
      await (async () => {
        await frames.acquire();
      })();
      const acquired = frames.acquire();
      for (let n = 0; n < 50; n++) {
        gc();
        await tick(10);
        const got = await Promise.race([acquired, tick(10).then(() => null)]);
        if (got) {
          got.release();
          frames.close();
          return true;
        }
      }
      throw new Error("a collected lease kept its slot");
    },

    /** A slot whose lease the isolate's collector takes unreleased goes back to the app. */
    async collectedInIsolate({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 2, slotSize: 4096 });
      const isolate = await create({ shared: { frames } });
      try {
        isolate.define(
          "plugin:lose",
          `import frames from "shared:frames";
          export async function lose() { await frames.acquire(); await frames.acquire(); return true; }
          export function churn() { let keep = 0; for (let k = 0; k < 4000; k++) keep += new Array(256).fill(k).length; return keep; }`,
        );
        const plugin = await isolate.import("plugin:lose");
        same(await plugin.call("lose"), true, "the isolate took both slots and dropped them");
        const back = [];
        for (let n = 0; n < 200 && back.length < 2; n++) {
          await plugin.call("churn");
          const abort = new AbortController();
          setTimeout(() => abort.abort(), 10);
          const got = await frames.acquire({ signal: abort.signal }).catch(() => null);
          if (got) back.push(got);
        }
        same(back.map((s) => s.index).sort(), [0, 1], "both slots came back");
        for (const s of back) s.release();
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },

    /** A lease is the host's memory: a VM-level heap limit does not count it. */
    async heapLimit({ create, SharedPool }) {
      const frames = new SharedPool({ slots: 2, slotSize: 48 << 20 });
      const isolate = await create({
        shared: { frames },
        limits: { memory: 64 << 20, shared: 128 << 20 },
      });
      try {
        isolate.define(
          "plugin:fill",
          `import frames from "shared:frames";
          export async function fill() {
            const held = [await frames.acquire(), await frames.acquire()];
            for (const s of held) new Uint8Array(s.bytes).fill(1);
            for (let k = 0; k < 64; k++) new ArrayBuffer(4 << 20);
            await new Promise(r => setTimeout(r, 10));
            const sum = held.reduce((n, s) => n + new Uint8Array(s.bytes)[(48 << 20) - 1], 0);
            for (const s of held) s.release();
            return sum;
          }`,
        );
        const plugin = await isolate.import("plugin:fill");
        same(await plugin.call("fill"), 2, "the isolate filled 96 MiB of slots under a 64 MiB heap limit");
        same(isolate.state, "running", "and kept running");
        return true;
      } finally {
        await isolate.terminate();
        frames.close();
      }
    },
  };
})();
