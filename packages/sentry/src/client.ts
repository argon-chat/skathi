import {
  addAutoIpAddressToSession,
  applySdkMetadata,
  Client,
  eventFromMessage,
  eventFromUnknownInput,
  type ClientOptions,
  type Event,
  type EventHint,
  type ParameterizedString,
  type Scope,
  type SeverityLevel,
} from "@sentry/core";
import { os } from "skathi:os";
import { homeRedactor, redactEvent } from "./privacy";

export interface SkathiClientOptions extends ClientOptions {
  /** Sends the user's IP address (as Sentry infers it) with events and sessions. */
  sendDefaultPii?: boolean;
}

export class SkathiClient extends Client<SkathiClientOptions> {
  constructor(options: SkathiClientOptions) {
    applySdkMetadata(options, "skathi", ["skathi", "core"]);
    super(options);
    // An unhandled JS error does not end a Skathi app, so it does not crash the session.
    this._unhandledSessionStatus = "unhandled";
    const redact = homeRedactor(os.homedir, os.platform === "win32");
    this.addEventProcessor((event) => redactEvent(event, redact));
    if (options.sendDefaultPii) {
      this.on("beforeSendSession", addAutoIpAddressToSession);
      this.addEventProcessor((event) => {
        if (event.user?.ip_address === undefined) event.user = { ...event.user, ip_address: "{{auto}}" };
        return event;
      });
    }
  }

  eventFromException(exception: unknown, hint?: EventHint): PromiseLike<Event> {
    const event = eventFromUnknownInput(this, this._options.stackParser, exception, hint);
    event.level = "error";
    return Promise.resolve(event);
  }

  eventFromMessage(message: ParameterizedString, level: SeverityLevel = "info", hint?: EventHint): PromiseLike<Event> {
    return Promise.resolve(
      eventFromMessage(this._options.stackParser, message, level, hint, this._options.attachStacktrace),
    );
  }

  /** Sends the counts of dropped events now, as the app goes away. */
  sendClientReports(): void {
    if (this._options.sendClientReports) this._flushOutcomes();
  }

  protected override _prepareEvent(
    event: Event,
    hint: EventHint,
    currentScope: Scope,
    isolationScope: Scope,
  ): PromiseLike<Event | null> {
    event.platform ??= "javascript";
    return super._prepareEvent(event, hint, currentScope, isolationScope);
  }
}
