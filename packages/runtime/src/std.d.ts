// The `skathi:*` modules: what the host itself gives every app, imported by name.

declare module "skathi:app" {
  export * from "@skathi-native/runtime/std/app";
}

declare module "skathi:binary" {
  export * from "@skathi-native/runtime/std/binary";
}

declare module "skathi:collections" {
  export * from "@skathi-native/runtime/std/collections";
}

declare module "skathi:diagnostics" {
  export * from "@skathi-native/runtime/std/diagnostics";
}

declare module "skathi:encoding" {
  export * from "@skathi-native/runtime/std/encoding";
}

declare module "skathi:ffi" {
  export * from "@skathi-native/runtime/std/ffi";
}

declare module "skathi:fs" {
  export * from "@skathi-native/runtime/std/fs";
}

declare module "skathi:gpu" {
  export * from "@skathi-native/runtime/std/gpu";
}

declare module "skathi:gamepad" {
  export * from "@skathi-native/runtime/std/gamepad";
}

declare module "skathi:image" {
  export * from "@skathi-native/runtime/std/image";
}

declare module "skathi:intrinsics" {
  export * from "@skathi-native/runtime/std/intrinsics";
}

declare module "skathi:isolator" {
  export * from "@skathi-native/runtime/std/isolator";
}

/** In an isolate: a pool the app granted under this name. */
declare module "shared:*" {
  const pool: import("@skathi-native/runtime/std/isolator").GrantedPool;
  export default pool;
}

declare module "skathi:memory" {
  export * from "@skathi-native/runtime/std/memory";
}

declare module "skathi:network" {
  export * from "@skathi-native/runtime/std/network";
}

declare module "skathi:numeric" {
  export * from "@skathi-native/runtime/std/numeric";
}

declare module "skathi:os" {
  export * from "@skathi-native/runtime/std/os";
}

declare module "skathi:power" {
  export * from "@skathi-native/runtime/std/power";
}

declare module "skathi:process" {
  export * from "@skathi-native/runtime/std/process";
}

declare module "skathi:runtime" {
  export * from "@skathi-native/runtime/std/runtime";
}

declare module "skathi:hid" {
  export * from "@skathi-native/runtime/std/hid";
}

declare module "skathi:serial" {
  export * from "@skathi-native/runtime/std/serial";
}

declare module "skathi:usb" {
  export * from "@skathi-native/runtime/std/usb";
}

declare module "skathi:sqlite" {
  export * from "@skathi-native/runtime/std/sqlite";
}

declare module "skathi:text" {
  export * from "@skathi-native/runtime/std/text";
}

declare module "skathi:time" {
  export * from "@skathi-native/runtime/std/time";
}

declare module "skathi:toml" {
  export * from "@skathi-native/runtime/std/toml";
}

declare module "skathi:units" {
  export * from "@skathi-native/runtime/std/units";
}
