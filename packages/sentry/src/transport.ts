import {
  createEnvelope,
  envelopeItemTypeToDataCategory,
  forEachEnvelopeItem,
  isRateLimited,
  serializeEnvelope,
  updateRateLimits,
  type BaseTransportOptions,
  type DataCategory,
  type Envelope,
  type RateLimits,
  type Transport,
  type TransportMakeRequestResponse,
} from "@sentry/core";
import type { Diagnostics, HostEvent } from "@skathi-native/runtime/std/diagnostics";

export type OutboxHost = Pick<Diagnostics, "outbox" | "onHostEvent">;

const CATEGORY = /^[A-Za-z0-9_-]{1,32}$/;
/** Held as well when the server limits every category: entries of these may wait in the outbox from an earlier run. */
const KNOWN_CATEGORIES = ["error", "default", "transaction", "session", "attachment", "internal", "span", "log_item"];

/**
 * A transport that writes each envelope to the host's outbox and resolves once it is written; the host sends it.
 * Rate limits come back as `outbox` host events and hold their categories in the host.
 */
export function makeOutboxTransport(host: OutboxHost): (options: BaseTransportOptions) => Transport {
  return (options) => {
    let limits: RateLimits = {};
    const held = new Map<string, number>();
    const categories = new Set<string>(KNOWN_CATEGORIES);

    const hold = (category: string, until: number) => {
      if (!CATEGORY.test(category) || (held.get(category) ?? 0) >= until) return;
      held.set(category, until);
      host.outbox.hold(category, until);
    };

    host.onHostEvent((event: HostEvent) => {
      if (event.type !== "outbox") return;
      const now = Date.now();
      limits = updateRateLimits(
        limits,
        {
          statusCode: event.status,
          headers: {
            "x-sentry-rate-limits": event.headers["x-sentry-rate-limits"] ?? null,
            "retry-after": event.headers["retry-after"] ?? null,
          },
        },
        now,
      );
      for (const [category, until] of Object.entries(limits)) {
        if (until <= now) continue;
        if (category === "all") for (const known of categories) hold(known, until);
        else hold(category, until);
      }
    });

    const send = (envelope: Envelope): PromiseLike<TransportMakeRequestResponse> => {
      const kept: Envelope[1][number][] = [];
      let category: DataCategory | undefined;
      forEachEnvelopeItem(envelope, (item, type) => {
        const itemCategory = envelopeItemTypeToDataCategory(type);
        if (isRateLimited(limits, itemCategory)) {
          options.recordDroppedEvent("ratelimit_backoff", itemCategory);
        } else {
          kept.push(item);
          category ??= itemCategory;
        }
      });
      if (!kept.length || category === undefined) return Promise.resolve({});
      categories.add(category);
      const body = serializeEnvelope(createEnvelope<Envelope>(envelope[0], kept as Envelope[1]));
      host.outbox.enqueue({
        url: options.url,
        headers: { "Content-Type": "application/x-sentry-envelope", ...options.headers },
        body,
        category,
        rewriteSentAt: true,
      });
      return Promise.resolve({});
    };

    return { send, flush: (timeout) => host.outbox.flush(timeout) };
  };
}
