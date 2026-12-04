import type { Breadcrumb, Event, StackFrame } from "@sentry/core";

/** Replaces `home` (and on Windows its `/` spelling, in any case) with `~`; `C:\Users\bob` is not the start of `C:\Users\bobby`. */
export function homeRedactor(home: string, windows: boolean): (text: string) => string {
  const trimmed = home.replace(/[\\/]+$/, "");
  if (trimmed.length < 2) return (text) => text;
  const spellings = windows ? [trimmed, trimmed.replaceAll("\\", "/")] : [trimmed];
  const escaped = [...new Set(spellings)].map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const pattern = new RegExp(`(?:${escaped.join("|")})(?![A-Za-z0-9_-])`, windows ? "gi" : "g");
  return (text) => text.replace(pattern, "~");
}

function frames(list: StackFrame[] | undefined, redact: (text: string) => string): void {
  for (const frame of list ?? []) {
    if (frame.filename) frame.filename = redact(frame.filename);
    if (frame.abs_path) frame.abs_path = redact(frame.abs_path);
  }
}

function breadcrumb(crumb: Breadcrumb, redact: (text: string) => string): void {
  if (crumb.message) crumb.message = redact(crumb.message);
  const data = crumb.data;
  if (!data) return;
  for (const key of Object.keys(data)) {
    const value: unknown = data[key];
    if (typeof value === "string") data[key] = redact(value);
  }
}

/** The event with the user's home folder out of its messages, exception values, frames and breadcrumbs. */
export function redactEvent(event: Event, redact: (text: string) => string): Event {
  if (event.message) event.message = redact(event.message);
  if (event.logentry?.message) event.logentry.message = redact(event.logentry.message);
  if (event.logentry?.params)
    event.logentry.params = event.logentry.params.map((p) => (typeof p === "string" ? redact(p) : p));
  for (const exception of event.exception?.values ?? []) {
    if (exception.value) exception.value = redact(exception.value);
    frames(exception.stacktrace?.frames, redact);
  }
  for (const thread of event.threads?.values ?? []) frames(thread.stacktrace?.frames, redact);
  for (const crumb of event.breadcrumbs ?? []) breadcrumb(crumb, redact);
  return event;
}
