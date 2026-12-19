export const WINDOWS = process.platform === "win32";
export const MACOS = process.platform === "darwin";
export const LINUX = process.platform === "linux";
/** The CI's Wayland session is headless sway, where windows float: no maximize, and the compositor keeps their size. */
export const WAYLAND = LINUX && !!process.env.WAYLAND_DISPLAY;

/** Platforms running the full pixel assertion suite. Wayland also supports explicit scene readback. */
export const SCREENSHOTS = !LINUX;

/** What is on screen: PrintWindow on Windows, elsewhere the last scene rendered again. */
export const ON_SCREEN = WINDOWS ? "print_window" : "render_to_image";
