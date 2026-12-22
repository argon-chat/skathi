// What `build.ts --watch` tells the `sk dev` that started it, over the process channel.

/** The start-up build is complete: everything in the output folder is this run's. */
export const STARTUP_BUILT = "startup-built";
/** It failed, and runs again at the next edit. */
export const STARTUP_FAILED = "startup-failed";
/** It failed for want of a compiler for the shaders the app imports. */
export const STARTUP_NO_COMPILER = "startup-no-compiler";
