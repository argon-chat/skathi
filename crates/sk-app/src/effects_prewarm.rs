//! `"effects"` in sk.config.json.
//! - `prewarm`: which of the app's `--shading` effects the renderers build ahead of the frame that
//!   first draws them. Off by default.
//! - `cache`: whether their compiled form is kept in the app's data folder between launches (on
//!   Windows, the DXBC fxc makes). On by default.

#[cfg(feature = "storages")]
use std::path::{Path, PathBuf};

use gpui::AppEffectsPrewarm;

fn configured(window_json: Option<&str>) -> AppEffectsPrewarm {
    let Some(config) = window_json.and_then(crate::json::parse) else {
        return AppEffectsPrewarm::Off;
    };
    let Some(prewarm) = config.get("effects").and_then(|e| e.get("prewarm")) else {
        return AppEffectsPrewarm::Off;
    };
    if let Some(on) = prewarm.as_bool() {
        return if on {
            AppEffectsPrewarm::All
        } else {
            AppEffectsPrewarm::Off
        };
    }
    let names = prewarm.as_arr().map(|names| {
        names
            .iter()
            .map(|name| {
                name.as_str()
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
            })
            .collect::<Option<Vec<_>>>()
    });
    match names.flatten() {
        Some(names) => AppEffectsPrewarm::Only(names),
        None => {
            log::warn!(
                "sk.config.json \"effects.prewarm\" must be true, false or a list of effect names; \
                 the app's effects are built in the first frame that draws them"
            );
            AppEffectsPrewarm::Off
        }
    }
}

/// At start, before the first window.
pub(crate) fn apply(window_json: Option<&str>) {
    gpui::set_app_effects_prewarm(configured(window_json));
}

/// `"effects": { "cache" }`: true unless it is `false`. Anything but a boolean is reported and
/// leaves the cache on, as a missing key does.
#[cfg(feature = "storages")]
pub(crate) fn cache_configured(window_json: Option<&str>) -> bool {
    let Some(cache) = window_json
        .and_then(crate::json::parse)
        .and_then(|config| config.get("effects").and_then(|e| e.get("cache")).cloned())
    else {
        return true;
    };
    cache.as_bool().unwrap_or_else(|| {
        log::warn!(
            "sk.config.json \"effects.cache\" must be true or false; the app's compiled effects are kept"
        );
        true
    })
}

/// The app's compiled shaders: `cache/shaders` in its data folder, beside `cache/http`.
/// `data_root` is that folder (`Builder::data_dir` or `SK_DATA_DIR`), or `None` for the default
/// per-user one.
#[cfg(feature = "storages")]
pub(crate) fn shader_cache_root(
    data_root: Option<&Path>,
    app_name: Option<&str>,
) -> Option<PathBuf> {
    let root = match data_root {
        Some(root) => root.to_path_buf(),
        None => {
            sk_storage::folders::user_folder("LOCALAPPDATA", &sk_storage::app_folder_name(app_name))
                .ok()?
        }
    };
    Some(root.join("cache").join("shaders"))
}

/// Where the compiled effects go: `dxbc` in [`shader_cache_root`].
#[cfg(feature = "storages")]
pub(crate) fn cache_dir(data_root: Option<&Path>, app_name: Option<&str>) -> Option<PathBuf> {
    Some(shader_cache_root(data_root, app_name)?.join("dxbc"))
}

/// At start, before the first window: the folder, or none when `"effects": { "cache": false }`.
#[cfg(feature = "storages")]
pub(crate) fn apply_cache(enabled: bool, data_root: Option<&Path>, app_name: Option<&str>) {
    gpui::set_shader_cache_dir(if enabled {
        cache_dir(data_root, app_name)
    } else {
        None
    });
}

#[cfg(all(test, feature = "storages"))]
mod tests {
    use super::*;

    #[test]
    fn the_cache_is_on_unless_the_config_says_false() {
        assert!(cache_configured(None));
        assert!(cache_configured(Some("{}")));
        assert!(cache_configured(Some(r#"{"effects":{"prewarm":true}}"#)));
        assert!(cache_configured(Some(r#"{"effects":{"cache":true}}"#)));
        assert!(!cache_configured(Some(r#"{"effects":{"cache":false}}"#)));
        assert!(cache_configured(Some(r#"{"effects":{"cache":"no"}}"#)));
    }

    #[test]
    fn the_folder_is_beside_the_http_cache() {
        let root = Path::new("data-root");
        assert_eq!(
            cache_dir(Some(root), None),
            Some(root.join("cache").join("shaders").join("dxbc"))
        );
    }
}
