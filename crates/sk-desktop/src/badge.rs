//! The app badge: the taskbar button's overlay icon on Windows, the Dock tile's label on macOS. Counts
//! show as Chromium shows them: up to 99, then "99+". And the progress bar drawn on the taskbar
//! button, the Dock tile, or a Linux dock's launcher entry.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "windows")]
mod win;

#[cfg(target_os = "linux")]
pub use linux::set_progress;
#[cfg(target_os = "macos")]
pub use mac::{set, set_progress};
#[cfg(target_os = "windows")]
pub use win::{set, set_progress};

/// `None` clears; `""` is the flag.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn label(contents: i64) -> Option<String> {
    match contents {
        0 => None,
        c if c < 0 => Some(String::new()),
        1..=99 => Some(contents.to_string()),
        _ => Some("99+".into()),
    }
}

/// `appWindow.setProgressBar`: the state, with the fraction done (0..=1) where it has one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    None,
    Normal(f64),
    Paused(f64),
    Error(f64),
    Indeterminate,
}

impl Progress {
    /// `None` for an unknown status. A missing or non-finite value is 0; the rest is clamped to 0..=1.
    pub fn parse(status: &str, value: Option<f64>) -> Option<Progress> {
        let v = value
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        Some(match status {
            "none" => Progress::None,
            "normal" => Progress::Normal(v),
            "paused" => Progress::Paused(v),
            "error" => Progress::Error(v),
            "indeterminate" => Progress::Indeterminate,
            _ => return None,
        })
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub fn fraction(self) -> Option<f64> {
        match self {
            Progress::None => None,
            Progress::Normal(v) | Progress::Paused(v) | Progress::Error(v) => Some(v),
            Progress::Indeterminate => Some(1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_cap_at_99_and_zero_clears() {
        assert_eq!(label(0), None);
        assert_eq!(label(-1).as_deref(), Some(""));
        assert_eq!(label(7).as_deref(), Some("7"));
        assert_eq!(label(99).as_deref(), Some("99"));
        assert_eq!(label(100).as_deref(), Some("99+"));
    }

    #[test]
    fn progress_values_are_clamped_and_unknown_states_refused() {
        assert_eq!(
            Progress::parse("normal", Some(1.5)),
            Some(Progress::Normal(1.0))
        );
        assert_eq!(
            Progress::parse("paused", Some(-2.0)),
            Some(Progress::Paused(0.0))
        );
        assert_eq!(
            Progress::parse("error", Some(f64::NAN)),
            Some(Progress::Error(0.0))
        );
        assert_eq!(Progress::parse("busy", Some(0.5)), None);
    }
}
