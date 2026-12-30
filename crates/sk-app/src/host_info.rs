use crate::json::Json;

pub(crate) const MINI_VARIANT: &str = if cfg!(sk_devtools) {
    "mini"
} else {
    "mini-no-devtools"
};

pub(crate) const ENGINE: &[(&str, bool)] = &[
    ("native-aot", cfg!(feature = "mini")),
    ("no-jsc", cfg!(feature = "mini")),
    ("no-jit", cfg!(feature = "mini")),
    ("no-wasm", cfg!(feature = "mini")),
];

/// Every part a host can be built without, as `--sk-host-info` and `runtime.features` of
/// `skathi:runtime` name the ones it has.
pub const FEATURES: &[(&str, bool)] = &[
    ("audio", cfg!(feature = "audio")),
    ("spatial-audio", cfg!(feature = "spatial-audio")),
    ("storages", cfg!(feature = "storages")),
    ("clipboard", cfg!(feature = "clipboard")),
    ("indexeddb", cfg!(feature = "indexeddb")),
    ("webgpu", cfg!(feature = "webgpu")),
    ("lottie", cfg!(feature = "lottie")),
    ("video", cfg!(feature = "video")),
    ("hotkeys", cfg!(feature = "hotkeys")),
    ("gamepad", cfg!(feature = "gamepad")),
    ("webview", cfg!(feature = "webview")),
    ("battery", cfg!(feature = "battery")),
    ("ffi", cfg!(feature = "ffi")),
    ("fs", cfg!(feature = "fs")),
    ("sqlite", cfg!(feature = "sqlite")),
    ("process", cfg!(feature = "process")),
    ("serial", cfg!(feature = "serial")),
    ("hid", cfg!(feature = "hid")),
    ("usb", cfg!(feature = "usb")),
    ("sockets", cfg!(feature = "sockets")),
    ("tray", cfg!(feature = "tray")),
    ("notifications", cfg!(feature = "notifications")),
    ("dialogs", cfg!(feature = "dialogs")),
    ("share", cfg!(feature = "share")),
    ("webauthn", cfg!(feature = "webauthn")),
    ("media-session", cfg!(feature = "media-session")),
    ("capture", cfg!(feature = "capture")),
    ("network", cfg!(feature = "network")),
    ("badge", cfg!(feature = "badge")),
    ("power", cfg!(feature = "power")),
    ("xdg-portal", cfg!(feature = "xdg-portal")),
    ("keyring", cfg!(feature = "keyring")),
];

pub(crate) fn metadata(
    variant: &str,
    edition: &str,
    arch: &str,
    extra_modules: &'static [String],
    trim: Json,
) -> Json {
    let mut features: Vec<Json> = Vec::new();
    for (on, name) in [
        (cfg!(feature = "prod"), "prod"),
        (cfg!(feature = "no-devtools"), "no-devtools"),
        (cfg!(sk_debugger), "debugger"),
    ]
    .into_iter()
    .chain(FEATURES.iter().chain(ENGINE).map(|&(name, on)| (on, name)))
    {
        if on {
            features.push(Json::s(name));
        }
    }
    let std_modules = crate::std_modules::carried()
        .chain(extra_modules.iter().map(String::as_str))
        .map(Json::s)
        .collect();
    // This metadata travels with the workload. Its builder's CPU may differ from the user's.
    let guaranteed = sk_intrinsics::Isa::ALL
        .into_iter()
        .filter(|isa| isa.is_guaranteed())
        .map(|isa| Json::s(isa.name()))
        .collect();
    #[cfg(feature = "mini")]
    let aot = crate::mini::manifest::host_identity();
    #[cfg(not(feature = "mini"))]
    let aot = Json::Null;
    // On Unix Mini links the system ICU directly, outside redjs.
    let icu = if cfg!(all(feature = "mini", unix)) {
        redjs::icu::Linked::System
    } else {
        redjs::icu::LINKED
    };
    Json::obj(vec![
        (
            "mode",
            Json::s(if cfg!(feature = "prod") {
                "prod"
            } else {
                "dev"
            }),
        ),
        ("aot", aot),
        ("skathi", Json::s(env!("SK_PKG_VERSION"))),
        ("protocol", Json::s(env!("SK_RUNTIME_PROTOCOL"))),
        ("crate", Json::s(env!("CARGO_PKG_VERSION"))),
        ("variant", Json::s(variant)),
        ("edition", Json::s(edition)),
        ("devtools", Json::Bool(cfg!(sk_devtools))),
        ("features", Json::arr(features)),
        ("stdModules", Json::arr(std_modules)),
        ("kernelF32Format", Json::n(1.0)),
        ("kernel32Format", Json::n(5.0)),
        #[cfg(all(feature = "mini", target_arch = "x86_64"))]
        ("kernelF32Avx2", Json::n(1.0)),
        #[cfg(all(feature = "mini", target_arch = "aarch64"))]
        ("kernelF32Neon", Json::n(1.0)),
        (
            "cpu",
            Json::obj(vec![
                ("arch", Json::s(arch)),
                ("guaranteed", Json::arr(guaranteed)),
            ]),
        ),
        ("trim", trim),
        ("jscPin", Json::s(env!("SK_JSC_PIN"))),
        (
            "payloadFormat",
            Json::n(f64::from(sk_payload::bank::FORMAT)),
        ),
        // With root ICU, sk build cuts the remaining locales from the data file.
        (
            "icu",
            Json::obj(vec![
                ("linked", Json::s(icu.as_str())),
                ("package", redjs::icu::package().map_or(Json::Null, Json::s)),
            ]),
        ),
        // What a dev host takes from `sk dev` in place, besides JS modules (`dev::poll_frame`).
        (
            "devReload",
            Json::arr(if cfg!(feature = "prod") {
                Vec::new()
            } else {
                vec![Json::s("effects")]
            }),
        ),
        #[cfg(feature = "mini")]
        ("profile", Json::s(env!("SK_MINI_PROFILE"))),
        #[cfg(not(feature = "mini"))]
        (
            "profile",
            Json::s(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }),
        ),
    ])
}

#[cfg(all(test, feature = "mini"))]
#[test]
fn host_reports_the_compiled_devtools_switch() {
    let (arch, target, kernel, other) = if cfg!(target_os = "macos") {
        ("arm64", "aarch64-macos", "kernelF32Neon", "kernelF32Avx2")
    } else if cfg!(target_os = "linux") {
        ("x64", "x86_64-linux", "kernelF32Avx2", "kernelF32Neon")
    } else {
        ("x64", "x86_64-windows", "kernelF32Avx2", "kernelF32Neon")
    };
    let info = metadata(MINI_VARIANT, "desktop", arch, &[], Json::arr(Vec::new()));
    assert_eq!(info.get(kernel), Some(&Json::n(1.0)));
    assert_eq!(info.get(other), None);
    if cfg!(unix) {
        assert_eq!(
            info.get("icu")
                .and_then(|icu| icu.get("linked"))
                .and_then(Json::as_str),
            Some("system")
        );
    }
    assert_eq!(
        info.get("variant").and_then(Json::as_str),
        Some(if cfg!(sk_devtools) {
            "mini"
        } else {
            "mini-no-devtools"
        })
    );
    assert_eq!(
        info.get("aot")
            .and_then(|aot| aot.get("target"))
            .and_then(Json::as_str),
        Some(target)
    );
    let modules = info.get("stdModules").unwrap().as_arr().unwrap();
    assert!(!modules.iter().any(|m| m.as_str() == Some("isolator")));
    assert_eq!(
        modules.iter().any(|m| m.as_str() == Some("sqlite")),
        cfg!(feature = "sqlite")
    );
    let features = info.get("features").unwrap().as_arr().unwrap();
    assert_eq!(
        info.get("devtools").and_then(Json::as_bool),
        Some(cfg!(sk_devtools))
    );
    assert_eq!(cfg!(sk_devtools), !cfg!(feature = "no-devtools"));
    assert_eq!(
        features.iter().any(|f| f.as_str() == Some("no-devtools")),
        !cfg!(sk_devtools)
    );
    for flag in ["native-aot", "no-jsc", "no-jit", "no-wasm"] {
        assert!(features.iter().any(|f| f.as_str() == Some(flag)), "{flag}");
    }
    for (flag, enabled) in FEATURES {
        assert_eq!(
            features.iter().any(|f| f.as_str() == Some(*flag)),
            *enabled,
            "{flag}"
        );
    }
    assert!(!cfg!(sk_debugger));
}
