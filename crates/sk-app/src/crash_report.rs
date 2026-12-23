//! What the crash reports of this process say about it, and the folder they go to.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The folder, and the lines every report starts with. An isolate's helper process gets them from the app.
pub(crate) type Details = (String, Vec<String>);

fn variant() -> &'static str {
    match (
        cfg!(feature = "prod"),
        cfg!(feature = "no-jit"),
        cfg!(feature = "no-devtools"),
    ) {
        (false, ..) => "dev",
        (true, true, true) => "aot-nojit",
        (true, true, false) => "aot-nojit-devtools",
        (true, false, true) => "no-devtools",
        (true, false, false) => "standard",
    }
}

pub(crate) fn details() -> Option<Details> {
    static DETAILS: OnceLock<Option<Details>> = OnceLock::new();
    DETAILS
        .get_or_init(|| {
            let folder = crate::stdlib::own_folder()?;
            let mut app = crate::boot_mode::app_name().unwrap_or_else(|| "(no name)".into());
            if let Some(version) = crate::crash_window::app_version() {
                app = format!("{app} {version}");
            }
            let platform = match std::env::consts::OS {
                "linux" if crate::embed::edition() == "iot" => "linux iot",
                os => os,
            };
            let mut lines = vec![
                format!("App: {app}"),
                format!(
                    "Host: Skathi {} {platform} {} {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::ARCH,
                    variant()
                ),
                format!("OS: {}", crate::crash_window::os_version()),
            ];
            let removed: Vec<_> = crate::trimmed::removed().map(|p| p.name).collect();
            if !removed.is_empty() {
                lines.push(format!("Removed: {}", removed.join(", ")));
            }
            if let Some(app) = crate::payload::get() {
                lines.push(format!("Build: {}", crate::payload::pack_id(&app.payload)));
            }
            Some((folder.join("crashes").to_str()?.to_string(), lines))
        })
        .clone()
}

/// Panics are reported from here on. The process that is the app's own also reports its faults.
pub(crate) fn start(own_process: bool) {
    if own_process {
        sk_crash::install();
    }
    sk_crash::hook_panics();
    sk_crash::configure(|| details().map(prepared));
}

/// In an isolate's helper process, with the app's own [`details`].
pub(crate) fn start_in_helper(details: Option<Details>) {
    let Some((folder, mut lines)) = details else {
        return;
    };
    lines.push("Process: isolate helper".into());
    sk_crash::install();
    sk_crash::hook_panics();
    sk_crash::configure(|| Some(prepared((folder, lines))));
}

fn prepared((folder, lines): Details) -> sk_crash::Details {
    sk_crash::Details {
        dir: PathBuf::from(folder),
        lines,
    }
}
