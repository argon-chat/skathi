import { expect, test } from "bun:test";
import { createEnvelope, type Envelope, type EventEnvelope, type SessionEnvelope } from "@sentry/core";
import type { HostEvent, OutboxEntry } from "@skathi-native/runtime/std/diagnostics";
import { makeOutboxTransport, type OutboxHost } from "../src/transport";

function fakeHost() {
  const listeners: ((event: HostEvent) => void)[] = [];
  const enqueued: OutboxEntry[] = [];
  const holds: [string, number][] = [];
  const flushes: (number | undefined)[] = [];
  const host: OutboxHost = {
    onHostEvent(listener) {
      listeners.push(listener);
      return () => listeners.splice(listeners.indexOf(listener), 1);
    },
    outbox: {
      enqueue: (entry) => (enqueued.push(entry), true),
      hold: (category, until) => void holds.push([category, until]),
      flush: (timeout) => (flushes.push(timeout), Promise.resolve(true)),
    },
  };
  const emit = (event: HostEvent) => listeners.forEach((listener) => listener(event));
  return { host, enqueued, holds, flushes, emit };
}

const eventEnvelope = (): Envelope =>
  createEnvelope<EventEnvelope>({ event_id: "a".repeat(32), sent_at: new Date().toISOString() }, [
    [{ type: "event" }, { event_id: "a".repeat(32), message: "boom" }],
  ]);

const sessionEnvelope = (): Envelope =>
  createEnvelope<SessionEnvelope>({ sent_at: new Date().toISOString() }, [
    [{ type: "session" }, { sid: "b".repeat(32), init: true, started: "", timestamp: "", status: "ok", errors: 0 }],
  ]);

const URL = "https://o1.ingest.sentry.io/api/2/envelope/?sentry_key=k&sentry_version=7";

test("writes each envelope to the outbox with its category and resolves", async () => {
  const { host, enqueued, flushes } = fakeHost();
  const transport = makeOutboxTransport(host)({ url: URL, recordDroppedEvent: () => {} });
  expect(await transport.send(eventEnvelope())).toEqual({});
  expect(enqueued).toHaveLength(1);
  const entry = enqueued[0]!;
  expect(entry).toMatchObject({
    url: URL,
    headers: { "Content-Type": "application/x-sentry-envelope" },
    category: "error",
    rewriteSentAt: true,
  });
  expect(typeof entry.body).toBe("string");
  const [header, item, payload] = (entry.body as string).split("\n");
  expect(JSON.parse(header!)).toHaveProperty("sent_at");
  expect(JSON.parse(item!)).toEqual({ type: "event" });
  expect(JSON.parse(payload!)).toMatchObject({ message: "boom" });
  await transport.flush(500);
  expect(flushes).toEqual([500]);
});

test("a rate limit holds its category in the host and drops the next envelope of it", async () => {
  const { host, enqueued, holds, emit } = fakeHost();
  const dropped: [string, string][] = [];
  const transport = makeOutboxTransport(host)({
    url: URL,
    recordDroppedEvent: (reason, category) => void dropped.push([reason, category]),
  });
  const before = Date.now();
  emit({
    type: "outbox",
    timestamp: before,
    category: "error",
    status: 429,
    headers: { "x-sentry-rate-limits": "60:error:organization" },
  });
  expect(holds).toHaveLength(1);
  const [category, until] = holds[0]!;
  expect(category).toBe("error");
  expect(until).toBeGreaterThanOrEqual(before + 60_000);

  await transport.send(eventEnvelope());
  expect(enqueued).toHaveLength(0);
  expect(dropped).toEqual([["ratelimit_backoff", "error"]]);

  await transport.send(sessionEnvelope());
  expect(enqueued.map((e) => e.category)).toEqual(["session"]);
});

test("Retry-After without categories holds every category", () => {
  const { host, holds, emit } = fakeHost();
  makeOutboxTransport(host)({ url: URL, recordDroppedEvent: () => {} });
  emit({ type: "outbox", timestamp: Date.now(), category: "error", status: 429, headers: { "retry-after": "30" } });
  const held = new Set(holds.map(([category]) => category));
  expect(held.has("error")).toBe(true);
  expect(held.has("session")).toBe(true);
});
