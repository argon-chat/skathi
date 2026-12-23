//! The parts `sk publish` can cut out of this host, and the ones it has cut.

use sk_runtime::redjs::trim::{self, Part};

struct Entry {
    part: &'static Part,
    present: fn() -> bool,
    /// What `payload::FEATURES` calls it.
    features: &'static [&'static str],
}

const PARTS: &[Entry] = &[
    #[cfg(feature = "webgpu")]
    Entry {
        part: &trim::WEB_GPU,
        present: trim::present::<{ trim::WEB_GPU.id }>,
        features: &["webgpu"],
    },
    #[cfg(feature = "audio")]
    Entry {
        part: &trim::WEB_AUDIO,
        present: trim::present::<{ trim::WEB_AUDIO.id }>,
        features: &["audio", "spatial-audio"],
    },
    #[cfg(feature = "lottie")]
    Entry {
        part: &sk_tree::LOTTIE,
        present: trim::present::<{ sk_tree::LOTTIE.id }>,
        features: &["lottie"],
    },
];

pub(crate) fn removed() -> impl Iterator<Item = &'static Part> {
    PARTS.iter().filter(|e| !(e.present)()).map(|e| e.part)
}

pub(crate) fn feature_removed(feature: &str) -> bool {
    PARTS
        .iter()
        .any(|e| e.features.contains(&feature) && !(e.present)())
}

/// What `scripts/release-hosts.ts` and `sk publish` read of each part.
pub(crate) fn host_info() -> crate::json::Json {
    use crate::json::Json;
    let parts = PARTS.iter().map(|Entry { part, present, .. }| {
        Json::obj(vec![
            ("id", Json::n(f64::from(part.id))),
            ("name", Json::s(part.name)),
            ("removed", Json::Bool(!present())),
            ("shown", Json::s(part.shown)),
            (
                "names",
                Json::arr(part.names.iter().map(|n| Json::s(*n)).collect()),
            ),
        ])
    });
    Json::arr(parts.collect())
}
