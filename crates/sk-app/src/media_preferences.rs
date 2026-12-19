use sk_css::{Contrast, Env};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Once,
};

static HIGH: AtomicBool = AtomicBool::new(false);
static INVERTED: AtomicBool = AtomicBool::new(false);
static START: Once = Once::new();

pub fn environment() -> Env {
    START.call_once(watch);
    let high = HIGH.load(Ordering::Relaxed);
    let env = Env {
        contrast: if high {
            forced_contrast()
        } else {
            Contrast::None
        },
        forced_colors: cfg!(target_os = "windows") && high,
        inverted_colors: INVERTED.load(Ordering::Relaxed),
        ..Default::default()
    };
    #[cfg(sk_devtools)]
    let env = OVERRIDE.with(|slot| {
        let values = slot.get();
        Env {
            contrast: values.contrast.unwrap_or(env.contrast),
            forced_colors: values.forced.unwrap_or(env.forced_colors),
            inverted_colors: values.inverted.unwrap_or(env.inverted_colors),
            landscape: values.landscape,
            scripting: values.scripting.unwrap_or(true),
            ..env
        }
    });
    env
}

#[cfg(not(target_os = "windows"))]
fn forced_contrast() -> Contrast {
    Contrast::More
}

#[cfg(target_os = "windows")]
fn forced_contrast() -> Contrast {
    use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_WINDOW, COLOR_WINDOWTEXT};
    // SAFETY: both indices are system palette constants.
    unsafe { palette_contrast(GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_WINDOWTEXT)) }
}

#[cfg(any(test, target_os = "windows"))]
fn palette_contrast(background: u32, text: u32) -> Contrast {
    fn luminance(color: u32) -> f32 {
        let linear = |shift: u32| {
            let v = ((color >> shift) & 255) as f32 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(0) + 0.7152 * linear(8) + 0.0722 * linear(16)
    }
    let a = luminance(background);
    let b = luminance(text);
    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    if ratio >= 7. {
        Contrast::More
    } else if ratio <= 2.5 {
        Contrast::Less
    } else {
        Contrast::Custom
    }
}

#[cfg(target_os = "windows")]
fn watch() {
    use windows::{Foundation::TypedEventHandler, UI::ViewManagement::AccessibilitySettings};
    let Ok(settings) = AccessibilitySettings::new() else {
        return;
    };
    let handler = TypedEventHandler::new(|sender: windows::core::Ref<AccessibilitySettings>, _| {
        if let Some(settings) = sender.as_ref() {
            HIGH.store(
                settings.HighContrast().unwrap_or_default(),
                Ordering::Relaxed,
            );
            sk_runtime::frames::wake();
        }
        Ok(())
    });
    let subscribed = settings.HighContrastChanged(&handler).is_ok();
    HIGH.store(
        settings.HighContrast().unwrap_or_default(),
        Ordering::Relaxed,
    );
    if subscribed {
        thread_local! {
            static SETTINGS: std::cell::OnceCell<AccessibilitySettings> =
                const { std::cell::OnceCell::new() };
        }
        SETTINGS.with(|s| {
            let _ = s.set(settings);
        });
    }
}

#[cfg(target_os = "macos")]
fn watch() {
    use objc2_app_kit::{NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification};
    fn update() {
        let workspace = NSWorkspace::sharedWorkspace();
        HIGH.store(
            workspace.accessibilityDisplayShouldIncreaseContrast(),
            Ordering::Relaxed,
        );
        INVERTED.store(
            workspace.accessibilityDisplayShouldInvertColors(),
            Ordering::Relaxed,
        );
    }
    // SAFETY: the process-lifetime block captures no borrowed state.
    unsafe {
        let _ = NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                None,
                &block2::RcBlock::new(|_| {
                    update();
                    sk_runtime::frames::wake();
                }),
            );
    }
    update();
}

#[cfg(all(target_os = "linux", feature = "xdg-portal"))]
fn watch() {
    use ashpd::desktop::settings::{Contrast, Settings};
    use futures::StreamExt;
    let _ = std::thread::Builder::new()
        .name("sk-contrast".into())
        .spawn(|| {
            futures::executor::block_on(async {
                let Ok(settings) = Settings::new().await else {
                    return;
                };
                let changes = settings.receive_contrast_changed().await;
                let update = |contrast| {
                    if HIGH.swap(contrast == Contrast::High, Ordering::Relaxed)
                        != (contrast == Contrast::High)
                    {
                        sk_runtime::frames::wake();
                    }
                };
                if let Ok(value) = settings.contrast().await {
                    update(value);
                }
                if let Ok(stream) = changes {
                    futures::pin_mut!(stream);
                    while let Some(value) = stream.next().await {
                        update(value);
                    }
                }
            })
        });
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", feature = "xdg-portal")
)))]
fn watch() {}

#[cfg(sk_devtools)]
#[derive(Clone, Copy, Default)]
struct Overrides {
    contrast: Option<Contrast>,
    forced: Option<bool>,
    inverted: Option<bool>,
    landscape: Option<bool>,
    scripting: Option<bool>,
    dark: Option<bool>,
    reduce_motion: Option<bool>,
}
#[cfg(sk_devtools)]
thread_local! {
    static OVERRIDE: std::cell::Cell<Overrides> = Default::default();
}

#[cfg(sk_devtools)]
pub fn command(
    feature: &str,
    value: &str,
) -> Result<sk_devtools_proto::reply::Media, &'static str> {
    let mut settings = OVERRIDE.get();
    let binary = |yes, no| {
        if value == "system" {
            Ok(None)
        } else if value == yes {
            Ok(Some(true))
        } else if value == no {
            Ok(Some(false))
        } else {
            Err("Use a media feature keyword or system")
        }
    };
    match feature {
        "orientation" => settings.landscape = binary("landscape", "portrait")?,
        "forced-colors" => settings.forced = binary("active", "none")?,
        "inverted-colors" => settings.inverted = binary("inverted", "none")?,
        "scripting" => settings.scripting = binary("enabled", "none")?,
        "prefers-color-scheme" => settings.dark = binary("dark", "light")?,
        "prefers-reduced-motion" => settings.reduce_motion = binary("reduce", "no-preference")?,
        "prefers-contrast" => {
            settings.contrast = if value == "system" {
                None
            } else {
                Some(
                    Contrast::from_keyword(value)
                        .ok_or("Use more, less, custom, no-preference or system")?,
                )
            }
        }
        _ => return Err("Specify a supported media feature"),
    }
    OVERRIDE.set(settings);
    sk_runtime::frames::wake();
    Ok(true)
}

/// `prefers-color-scheme` and `prefers-reduced-motion` as the window reports them, overridden.
pub fn scheme(dark: bool, reduce_motion: bool) -> (bool, bool) {
    #[cfg(sk_devtools)]
    {
        let values = OVERRIDE.get();
        (
            values.dark.unwrap_or(dark),
            values.reduce_motion.unwrap_or(reduce_motion),
        )
    }
    #[cfg(not(sk_devtools))]
    (dark, reduce_motion)
}

/// The overridden features with their keywords.
#[cfg(sk_devtools)]
pub fn overrides() -> Vec<(&'static str, String)> {
    let v = OVERRIDE.get();
    let pick =
        |on: Option<bool>, yes: &str, no: &str| on.map(|on| if on { yes } else { no }.to_owned());
    [
        ("orientation", pick(v.landscape, "landscape", "portrait")),
        ("forced-colors", pick(v.forced, "active", "none")),
        ("inverted-colors", pick(v.inverted, "inverted", "none")),
        ("scripting", pick(v.scripting, "enabled", "none")),
        ("prefers-color-scheme", pick(v.dark, "dark", "light")),
        (
            "prefers-reduced-motion",
            pick(v.reduce_motion, "reduce", "no-preference"),
        ),
        (
            "prefers-contrast",
            v.contrast.map(|c| c.as_str().to_owned()),
        ),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forced_palette_distinguishes_contrast_levels() {
        assert_eq!(palette_contrast(0, 0xffffff), Contrast::More);
        assert_eq!(palette_contrast(0xffffff, 0x777777), Contrast::Custom);
        assert_eq!(palette_contrast(0xcccccc, 0xffffff), Contrast::Less);
    }
    #[cfg(sk_devtools)]
    #[test]
    fn media_overrides_change_matching_and_reset() {
        for (name, value) in [
            ("orientation", "landscape"),
            ("scripting", "none"),
            ("forced-colors", "active"),
            ("inverted-colors", "inverted"),
            ("prefers-contrast", "less"),
        ] {
            assert!(command(name, value).is_ok());
            assert!(sk_css::match_media(&format!("({name}:{value})"), &environment()).unwrap());
            assert!(command(name, "system").is_ok());
        }
        assert!(environment().scripting);
        assert!(environment().landscape.is_none());
    }
}
