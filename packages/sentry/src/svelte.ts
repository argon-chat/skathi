import { captureException } from "@sentry/core";

/** Reports an error a Svelte component threw, with the component's name when given. Returns the event ID. */
export function captureSvelteError(error: unknown, componentName?: string): string {
  return captureException(error, {
    mechanism: { handled: true, type: "svelte" },
    ...(componentName !== undefined && { captureContext: { contexts: { svelte: { componentName } } } }),
  });
}

/**
 * An `onerror` for `<svelte:boundary>` that reports the error, then calls `then` (to log it or show a fallback).
 * `<svelte:boundary onerror={reportBoundaryError("Editor")}>`.
 */
export function reportBoundaryError(
  componentName?: string,
  then?: (error: unknown, reset: () => void) => void,
): (error: unknown, reset: () => void) => void {
  return (error, reset) => {
    captureSvelteError(error, componentName);
    then?.(error, reset);
  };
}
