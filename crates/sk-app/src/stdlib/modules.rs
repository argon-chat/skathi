/// Every `skathi:*` module of Skathi's own library, as `STD_MODULES` in packages/cli/runtime-path.ts.
/// Each is importable in every host; one whose part was left out throws NotSupportedError when used.
pub(crate) const MODULES: &[&str] = &[
    "app",
    "binary",
    "collections",
    "diagnostics",
    "encoding",
    "ffi",
    "fs",
    "gamepad",
    "gpu",
    "hid",
    "image",
    "intrinsics",
    "isolator",
    "memory",
    "network",
    "numeric",
    "os",
    "power",
    "process",
    "runtime",
    "serial",
    "sqlite",
    "text",
    "time",
    "toml",
    "units",
    "usb",
];

/// The modules of [`MODULES`] whose part this host was built with; the rest import as stand-ins.
pub(crate) fn carried() -> impl Iterator<Item = &'static str> {
    MODULES.iter().copied().filter(|name| match *name {
        "ffi" => cfg!(feature = "ffi"),
        "fs" => cfg!(feature = "fs"),
        "gamepad" => cfg!(feature = "gamepad"),
        "gpu" => cfg!(feature = "webgpu"),
        "hid" => cfg!(feature = "hid"),
        "isolator" => !cfg!(feature = "mini"),
        "network" => cfg!(any(feature = "network", feature = "sockets")),
        "power" => cfg!(feature = "power"),
        "process" => cfg!(feature = "process"),
        "sqlite" => cfg!(feature = "sqlite"),
        "serial" => cfg!(feature = "serial"),
        "usb" => cfg!(feature = "usb"),
        _ => true,
    })
}

/// The modules of [`MODULES`] a worker has, as `WORKER_STD_MODULES` in packages/cli/runtime-path.ts.
pub(crate) const WORKER_MODULES: &[&str] = &[
    "binary",
    "collections",
    "encoding",
    "ffi",
    "fs",
    "gpu",
    "image",
    "intrinsics",
    "memory",
    "network",
    "numeric",
    "os",
    "power",
    "process",
    "runtime",
    "sqlite",
    "text",
    "time",
    "toml",
    "units",
];
