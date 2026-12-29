use crate::gpu_setup;

// `SK_LOG` turns on gpui's own log records: a bare level or `RUST_LOG`-style per-target directives
// (`SK_LOG=off,gpui=debug`). Records are teed into `sk_tree::log`, from whatever thread logs them.
struct StderrLogger {
    /// Longest prefix first, so `gpui::window` beats `gpui`.
    directives: Vec<(String, log::LevelFilter)>,
    default: log::LevelFilter,
}

/// `::`-boundary-aware prefix match: `gpui_platform_windows` must not match a `gpui` directive.
fn target_matches(target: &str, prefix: &str) -> bool {
    target.len() >= prefix.len()
        && target.starts_with(prefix)
        && (target.len() == prefix.len() || target[prefix.len()..].starts_with("::"))
}

impl StderrLogger {
    fn level_for(&self, target: &str) -> log::LevelFilter {
        for (prefix, l) in &self.directives {
            if target_matches(target, prefix) {
                return *l;
            }
        }
        self.default
    }
}

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level_for(metadata.target())
    }
    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("[{} {}] {}", record.level(), record.target(), record.args());
        // stderr first: unbuffered, so a message logged on the way to `abort()` still gets out.
        eprintln!("{line}");
        tee(record.level(), line);
    }
    fn flush(&self) {}
}

fn kind_of(level: log::Level) -> &'static str {
    match level {
        log::Level::Error => "error",
        log::Level::Warn => "warn",
        _ => "log",
    }
}

fn tee(level: log::Level, line: String) {
    sk_tree::log::record(kind_of(level), line);
}

fn parse_level(word: &str) -> Option<log::LevelFilter> {
    match word.trim().to_ascii_lowercase().as_str() {
        "" | "info" | "1" | "true" => Some(log::LevelFilter::Info),
        "off" | "0" | "false" => Some(log::LevelFilter::Off),
        "error" => Some(log::LevelFilter::Error),
        "warn" => Some(log::LevelFilter::Warn),
        "debug" => Some(log::LevelFilter::Debug),
        "trace" => Some(log::LevelFilter::Trace),
        _ => None,
    }
}

pub(crate) fn install() {
    let spec = std::env::var("SK_LOG").unwrap_or_default();
    let mut default = log::LevelFilter::Off;
    let mut directives: Vec<(String, log::LevelFilter)> = Vec::new();
    let mut saw_bare = false;
    // Asked for with `Builder::gpu_debug`: its messages are shown without `SK_LOG` too.
    if spec.is_empty() && gpu_setup::gpu_debug_layer().is_ok() {
        for target in ["d3d12", "wgpu_hal"] {
            directives.push((target.into(), log::LevelFilter::Warn));
        }
    }
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.split_once('=') {
            Some((target, level)) => match parse_level(level) {
                Some(l) => directives.push((target.trim().to_string(), l)),
                None => eprintln!("[sk] SK_LOG: {level:?} is not a level — ignoring {part:?}"),
            },
            None => match parse_level(part) {
                Some(l) => {
                    default = l;
                    saw_bare = true;
                }
                None => eprintln!("[sk] SK_LOG={part:?} is not a level — using info"),
            },
        }
    }
    // `SK_LOG=gpui=debug` alone means that target only; an unset `SK_LOG` must stay Off.
    if !saw_bare && directives.is_empty() && !spec.is_empty() {
        default = log::LevelFilter::Info;
    }
    directives.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    let max = directives
        .iter()
        .map(|(_, l)| *l)
        .chain([default])
        .max()
        .unwrap_or(default);
    let logger: &'static StderrLogger = Box::leak(Box::new(StderrLogger {
        directives,
        default,
    }));
    if log::set_logger(logger).is_ok() {
        // Must be the loosest directive, or records are dropped before `enabled` sees their target.
        log::set_max_level(max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::LevelFilter as L;

    fn logger(spec: &[(&str, L)], default: L) -> StderrLogger {
        let mut directives: Vec<(String, L)> =
            spec.iter().map(|(t, l)| ((*t).to_string(), *l)).collect();
        directives.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        StderrLogger {
            directives,
            default,
        }
    }

    #[test]
    fn the_longest_matching_directive_wins() {
        let l = logger(&[("gpui", L::Warn), ("gpui::window", L::Debug)], L::Off);
        assert_eq!(l.level_for("gpui::window"), L::Debug);
        assert_eq!(l.level_for("gpui::platform"), L::Warn);
        assert_eq!(l.level_for("sk_tree"), L::Off);
    }

    #[test]
    fn target_boundaries_are_module_separators() {
        assert!(target_matches("gpui::window", "gpui"));
        assert!(target_matches("gpui", "gpui"));
        assert!(!target_matches("gpui_platform_windows::events", "gpui"));
    }
}
