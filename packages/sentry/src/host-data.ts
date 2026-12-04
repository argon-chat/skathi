import {
  getBreadcrumbLogLevelFromHttpStatusCode,
  severityLevelFromString,
  type Breadcrumb,
  type Contexts,
} from "@sentry/core";
import type { DiagnosticsContext, HostEvent } from "@skathi-native/runtime/std/diagnostics";

/** The host's context as Sentry's standard contexts. */
export function contextsOf(context: DiagnosticsContext): Contexts {
  const { os, device, gpu, app, runtime, culture } = context;
  const screen = device.screen;
  const contexts: Contexts = {
    os: {
      name: os.name,
      version: os.version,
      ...(os.kernelVersion !== undefined && { kernel_version: os.kernelVersion }),
    },
    device: {
      arch: device.arch,
      processor_count: device.cores,
      ...(device.cpu !== undefined && { cpu_description: device.cpu }),
      ...(device.memory !== undefined && { memory_size: device.memory }),
      ...(screen && {
        screen_width_pixels: Math.round(screen.width * screen.scale),
        screen_height_pixels: Math.round(screen.height * screen.scale),
        screen_resolution: `${Math.round(screen.width * screen.scale)}x${Math.round(screen.height * screen.scale)}`,
        screen_density: screen.scale,
      }),
    },
    app: {
      app_name: app.name,
      app_version: app.version,
      app_start_time: new Date(app.startTime).toISOString(),
      ...(app.build !== undefined && { app_build: app.build }),
    },
    runtime: { name: "skathi", version: runtime.version, edition: runtime.edition, engine: runtime.engine },
    culture: { locale: culture.locale, timezone: culture.timeZone },
  };
  if (gpu) {
    contexts["gpu"] = {
      name: gpu.name,
      ...(gpu.vendor !== undefined && { vendor_name: gpu.vendor }),
      ...(gpu.driver !== undefined && { version: gpu.driver }),
      software: gpu.software,
    };
  }
  return contexts;
}

/** The breadcrumb a host event leaves; `undefined` for events that are not one. */
export function breadcrumbOf(event: HostEvent): Breadcrumb | undefined {
  const timestamp = event.timestamp / 1000;
  switch (event.type) {
    case "console":
      return {
        category: "console",
        level: severityLevelFromString(event.level),
        message: event.message,
        data: { logger: "console" },
        timestamp,
      };
    case "http": {
      const level = event.status === 0 ? "error" : getBreadcrumbLogLevelFromHttpStatusCode(event.status);
      return {
        type: "http",
        category: event.api,
        ...(level !== undefined && { level }),
        data: {
          method: event.method,
          url: event.url,
          ...(event.status !== 0 && { status_code: event.status }),
          duration: event.duration,
        },
        timestamp,
      };
    }
    case "app.lifecycle":
      return {
        type: "navigation",
        category: "app.lifecycle",
        data: { state: event.action, window: event.window },
        timestamp,
      };
    default:
      return undefined;
  }
}
