import {
  dedupeIntegration,
  eventFiltersIntegration,
  getIntegrationsToSetup,
  initAndBind,
  linkedErrorsIntegration,
  type Client,
  type Options,
  type Integration,
} from "@sentry/core";
import { app } from "skathi:app";
import { diagnostics, type DiagnosticsContext } from "skathi:diagnostics";
import { eventBudgetIntegration } from "./budget";
import { SkathiClient, type SkathiClientOptions } from "./client";
import {
  debugIdsIntegration,
  globalHandlersIntegration,
  hostBreadcrumbsIntegration,
  skathiContextIntegration,
  skathiSessionIntegration,
} from "./integrations";
import { jscStackParser } from "./stack";
import { makeOutboxTransport } from "./transport";

export interface SkathiOptions extends Omit<Options, "tunnel" | "transport" | "stackParser"> {
  /** Where envelopes go instead of the DSN's endpoint: a URL that forwards them to Sentry. */
  tunnel?: string;
  /** Error events with the same fingerprint kept per minute; `false` keeps them all. Default 5. */
  eventBudget?: number | false;
  /** Sends the user's IP address (as Sentry infers it) with events and sessions. */
  sendDefaultPii?: boolean;
}

/** The integrations `init()` installs unless `defaultIntegrations` says otherwise. */
export function getDefaultIntegrations(options: Pick<SkathiOptions, "eventBudget"> = {}): Integration[] {
  return [
    eventFiltersIntegration(),
    dedupeIntegration(),
    linkedErrorsIntegration(),
    globalHandlersIntegration(),
    skathiContextIntegration(),
    debugIdsIntegration(),
    hostBreadcrumbsIntegration(),
    skathiSessionIntegration(),
    ...(options.eventBudget === false ? [] : [eventBudgetIntegration(options.eventBudget ?? 5)]),
  ];
}

function hostContext(): DiagnosticsContext | undefined {
  try {
    return diagnostics.context();
  } catch {
    return undefined;
  }
}

/** Starts reporting to Sentry through the host's outbox. Returns the client, or `undefined` on a host without `skathi:diagnostics`. */
export function init(options: SkathiOptions = {}): Client | undefined {
  const context = hostContext();
  if (!context) {
    console.warn("[sentry] this host has no skathi:diagnostics; nothing is reported. Update Skathi to use Sentry.");
    return undefined;
  }
  const { eventBudget, tunnel, defaultIntegrations, integrations, ...rest } = options;
  const dist = options.dist ?? context.app.build;
  const clientOptions: SkathiClientOptions = {
    ...rest,
    release: options.release ?? (context.app.version || app.getVersion()),
    ...(dist !== undefined && { dist }),
    ...(tunnel !== undefined && { tunnel }),
    sendClientReports: options.sendClientReports ?? true,
    stackParser: jscStackParser(diagnostics.sourceSections()),
    transport: makeOutboxTransport(diagnostics),
    integrations: getIntegrationsToSetup({
      defaultIntegrations: defaultIntegrations ?? getDefaultIntegrations({ eventBudget: eventBudget ?? 5 }),
      ...(integrations !== undefined && { integrations }),
    }),
  };
  return initAndBind(SkathiClient, clientOptions);
}

/** Records the user's answer to sending reports; the host keeps it across launches. `false` drops what is queued. */
export function setConsent(consent: boolean): void {
  diagnostics.setConsent(consent);
}

export { eventBudgetIntegration, EventBudget } from "./budget";
export { SkathiClient, type SkathiClientOptions } from "./client";
export {
  debugIdsIntegration,
  globalHandlersIntegration,
  hostBreadcrumbsIntegration,
  skathiContextIntegration,
  skathiSessionIntegration,
  type GlobalHandlersOptions,
  type HostBreadcrumbsOptions,
} from "./integrations";
export { jscStackParser, parseJscStackLine } from "./stack";
export { makeOutboxTransport, type OutboxHost } from "./transport";

export {
  addBreadcrumb,
  addEventProcessor,
  captureEvent,
  captureException,
  captureFeedback,
  captureMessage,
  close,
  dedupeIntegration,
  eventFiltersIntegration,
  extraErrorDataIntegration,
  flush,
  getClient,
  getCurrentScope,
  getGlobalScope,
  getIsolationScope,
  lastEventId,
  linkedErrorsIntegration,
  metrics,
  rewriteFramesIntegration,
  setContext,
  setExtra,
  setExtras,
  setTag,
  setTags,
  setUser,
  startInactiveSpan,
  startSpan,
  startSpanManual,
  withScope,
} from "@sentry/core";
export type { Breadcrumb, Event, EventHint, Integration, Scope, SeverityLevel, User } from "@sentry/core";
