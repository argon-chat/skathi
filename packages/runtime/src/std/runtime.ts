// `skathi:runtime`: the Skathi this app runs on and how the app reached it. The host installs the objects.

/** The set of APIs the host was built for. */
export type Edition = "desktop" | "iot" | "mobile";

/** A part a host can be built without, or how its engine was built. */
export type Feature =
  | "audio"
  | "spatial-audio"
  | "storages"
  | "clipboard"
  | "indexeddb"
  | "webgpu"
  | "lottie"
  | "video"
  | "hotkeys"
  | "gamepad"
  | "webview"
  | "battery"
  | "ffi"
  | "fs"
  | "process"
  | "serial"
  | "hid"
  | "usb"
  | "sockets"
  | "tray"
  | "notifications"
  | "dialogs"
  | "share"
  | "webauthn"
  | "media-session"
  | "capture"
  | "network"
  | "badge"
  | "power"
  | "x11"
  | "accessibility"
  | "xdg-portal"
  | "keyring"
  | "devtools"
  | "native-aot"
  | "no-jit"
  | "no-wasm";

export interface Runtime {
  /** The Skathi version of the host, not the app's own (`app.getVersion()`). */
  readonly version: string;
  readonly edition: Edition;
  /** The optional parts this host was built with. */
  readonly features: ReadonlySet<Feature>;
}

interface RuntimeStatics {
  readonly prototype: Runtime;
  /** The app's code is running from its native image. False after a reload, which runs the bundle. */
  isAot(): boolean;
  /** The app needs no file beside its executable. */
  isSingleFile(): boolean;
}

declare const __sk_std: { Runtime: RuntimeStatics; runtime: Runtime };

export const Runtime: RuntimeStatics = __sk_std.Runtime;
export const runtime: Runtime = __sk_std.runtime;
