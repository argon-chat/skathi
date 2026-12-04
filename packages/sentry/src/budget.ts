import { defineIntegration, type Event } from "@sentry/core";

const WINDOW_MS = 60_000;
const MAX_KEYS = 200;

function fingerprintOf(event: Event): string {
  if (event.fingerprint?.length && !event.fingerprint.includes("{{ default }}")) return event.fingerprint.join("\n");
  const first = event.exception?.values?.[0];
  return `${first?.type ?? event.level ?? ""}:${first?.value ?? event.message ?? ""}`.slice(0, 200);
}

/** At most `perMinute` error events with the same fingerprint in any minute; the rest are dropped. */
export class EventBudget {
  readonly #perMinute: number;
  readonly #slots = new Map<string, { start: number; count: number }>();

  constructor(perMinute: number) {
    this.#perMinute = perMinute;
  }

  admit(event: Event, now = Date.now()): boolean {
    const key = fingerprintOf(event);
    if (!key.trim()) return true;
    const slot = this.#slots.get(key);
    if (!slot || now - slot.start >= WINDOW_MS) {
      if (!slot && this.#slots.size >= MAX_KEYS) {
        for (const [k, s] of this.#slots) if (now - s.start >= WINDOW_MS) this.#slots.delete(k);
        if (this.#slots.size >= MAX_KEYS) this.#slots.clear();
      }
      this.#slots.set(key, { start: now, count: 1 });
      return true;
    }
    slot.count++;
    return slot.count <= this.#perMinute;
  }
}

export const eventBudgetIntegration = defineIntegration((perMinute: number = 5) => {
  const budget = new EventBudget(perMinute);
  return {
    name: "EventBudget",
    processEvent: (event: Event) => (event.type !== undefined || budget.admit(event) ? event : null),
  };
});
