import {
  addBreadcrumb,
  captureEvent,
  captureException,
  captureSession,
  defineIntegration,
  endSession,
  eventFromUnknownInput,
  getClient,
  isError,
  isPrimitive,
  isSentryRequestUrl,
  makeSession,
  startSession,
  updateSession,
  type Client,
  type Event as SentryEvent,
  type EventHint,
  type Session,
  type SessionStatus,
} from "@sentry/core";
import { diagnostics, type PreviousSession } from "skathi:diagnostics";
import { SkathiClient } from "./client";
import { breadcrumbOf, contextsOf } from "./host-data";
import { parseJscStackLine } from "./stack";

export interface GlobalHandlersOptions {
  /** Calls `preventDefault()` on the events it reports, so the host does not log them as well. Default false. */
  preventDefault?: boolean;
}

/** Reports the global `error` and `unhandledrejection` events: throws no one caught and rejections no one handled. */
export const globalHandlersIntegration = defineIntegration((options: GlobalHandlersOptions = {}) => ({
  name: "GlobalHandlers",
  setup(client: Client) {
    const sections = diagnostics.sourceSections();
    const report = (event: SentryEvent | undefined, error: unknown, type: string) => {
      const hint: EventHint = { originalException: error, mechanism: { handled: false, type } };
      if (event) captureEvent(event, hint);
      else captureException(error, hint);
    };

    addEventListener("error", (ev: ErrorEvent) => {
      if (getClient() !== client) return;
      const error: unknown = ev.error ?? ev.message;
      if (isError(error)) {
        report(undefined, error, "auto.skathi.global_handlers.onerror");
      } else {
        const event = eventFromUnknownInput(client, client.getOptions().stackParser, error);
        const frame = ev.filename ? parseJscStackLine(`@${ev.filename}:${ev.lineno}:${ev.colno}`, sections) : undefined;
        const exception = event.exception?.values?.[0];
        if (exception) {
          if (frame) exception.stacktrace = { frames: [frame] };
          else delete exception.stacktrace;
        }
        event.level = "error";
        report(event, error, "auto.skathi.global_handlers.onerror");
      }
      if (options.preventDefault) ev.preventDefault();
    });

    addEventListener("unhandledrejection", (ev: Event) => {
      if (getClient() !== client) return;
      const reason: unknown = "reason" in ev ? ev.reason : undefined;
      const type = "auto.skathi.global_handlers.onunhandledrejection";
      if (isPrimitive(reason)) {
        report(
          {
            level: "error",
            exception: {
              values: [
                {
                  type: "UnhandledRejection",
                  value: `Non-Error promise rejection captured with value: ${String(reason)}`,
                },
              ],
            },
          },
          reason,
          type,
        );
      } else {
        report(undefined, reason, type);
      }
      if (options.preventDefault) ev.preventDefault();
    });
  },
}));

/** Fills the os, device, gpu, app, runtime and culture contexts from the host. */
export const skathiContextIntegration = defineIntegration(() => ({
  name: "SkathiContext",
  processEvent(event: SentryEvent) {
    const ours = contextsOf(diagnostics.context());
    const contexts = { ...event.contexts };
    for (const [key, value] of Object.entries(ours)) contexts[key] = { ...value, ...contexts[key] };
    event.contexts = contexts;
    return event;
  },
}));

/** Names the debug IDs of the app's scripts, so Sentry finds the source maps `skathi-sentry upload` sent. */
export const debugIdsIntegration = defineIntegration(() => {
  let images: { type: "sourcemap"; code_file: string; debug_id: string }[] = [];
  return {
    name: "DebugIds",
    setup() {
      images = Object.entries(diagnostics.debugIds()).map(([code_file, debug_id]) => ({
        type: "sourcemap" as const,
        code_file,
        debug_id,
      }));
    },
    processEvent(event: SentryEvent) {
      if (!images.length || !event.exception?.values?.length) return event;
      const known = new Set((event.debug_meta?.images ?? []).map((image) => image.code_file));
      const missing = images.filter((image) => !known.has(image.code_file));
      if (missing.length)
        event.debug_meta = { ...event.debug_meta, images: [...(event.debug_meta?.images ?? []), ...missing] };
      return event;
    },
  };
});

export interface HostBreadcrumbsOptions {
  console?: boolean;
  http?: boolean;
  lifecycle?: boolean;
}

/** Breadcrumbs from the host's own events: console lines, fetch and XHR requests, window lifecycle. */
export const hostBreadcrumbsIntegration = defineIntegration((options: HostBreadcrumbsOptions = {}) => ({
  name: "HostBreadcrumbs",
  setup(client: Client) {
    const off = diagnostics.onHostEvent((event) => {
      if (getClient() !== client) return;
      if (event.type === "console" && options.console === false) return;
      if (event.type === "app.lifecycle" && options.lifecycle === false) return;
      if (event.type === "http" && (options.http === false || isSentryRequestUrl(event.url, client))) return;
      const breadcrumb = breadcrumbOf(event);
      if (breadcrumb) addBreadcrumb(breadcrumb, { event });
    });
    client.on("close", off);
  },
}));

interface StoredSession {
  sid: string;
  started: number;
  timestamp: number;
  status: SessionStatus;
  errors: number;
  release?: string;
  environment?: string;
  did?: string;
}

function storedSession(data: unknown): StoredSession | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const d = data as Partial<Record<keyof StoredSession, unknown>>;
  if (typeof d.sid !== "string" || typeof d.started !== "number" || typeof d.timestamp !== "number") return undefined;
  if (typeof d.status !== "string" || typeof d.errors !== "number") return undefined;
  return {
    sid: d.sid,
    started: d.started,
    timestamp: d.timestamp,
    status: d.status as SessionStatus,
    errors: d.errors,
    ...(typeof d.release === "string" && { release: d.release }),
    ...(typeof d.environment === "string" && { environment: d.environment }),
    ...(typeof d.did === "string" && { did: d.did }),
  };
}

function toStored(session: Session): StoredSession {
  return {
    sid: session.sid,
    started: session.started,
    timestamp: session.timestamp,
    status: session.status,
    errors: session.errors,
    ...(session.release !== undefined && { release: session.release }),
    ...(session.environment !== undefined && { environment: session.environment }),
    ...(session.did !== undefined && { did: String(session.did) }),
  };
}

function reportAbnormal(previous: PreviousSession | null, client: Client): void {
  if (previous?.status !== "abnormal") return;
  const last = storedSession(previous.data);
  if (!last || last.status !== "ok") return;
  const session = makeSession({ sid: last.sid });
  updateSession(session, {
    started: last.started,
    timestamp: last.timestamp,
    init: false,
    errors: last.errors,
    status: "abnormal",
    ...(last.release !== undefined && { release: last.release }),
    ...(last.environment !== undefined && { environment: last.environment }),
    ...(last.did !== undefined && { did: last.did }),
  });
  client.sendSession(session);
}

/**
 * Release health: a session per launch under the host's session ID, ended as exited on `pagehide`. A launch that
 * ended any other way is reported as abnormal on the next one.
 */
export const skathiSessionIntegration = defineIntegration(() => ({
  name: "SkathiSession",
  setup(client: Client) {
    const { current, previous } = diagnostics.session();
    reportAbnormal(previous, client);
    const session = startSession({ sid: current.id.replaceAll("-", ""), started: current.started / 1000 });
    client.on("beforeSendSession", (sent) => {
      if (!("aggregates" in sent) && sent.sid === session.sid) diagnostics.updateSession(toStored(sent));
    });
    captureSession();
    addEventListener("pagehide", () => {
      if (getClient() !== client) return;
      endSession();
      if (client instanceof SkathiClient) client.sendClientReports();
    });
  },
}));
