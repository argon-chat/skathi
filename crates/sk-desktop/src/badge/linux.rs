//! The progress bar as the Unity launcher entry's (`com.canonical.Unity.LauncherEntry`), which KDE's
//! task manager, Dash to Dock and Plank draw on the app's icon. A dock that does not listen shows nothing.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use zbus::Variant;

use super::Progress;

type Update = (String, Option<f64>);

/// The publisher and when it was last started, so a missing session bus is retried at most every
/// [`RETRY`] rather than on every update.
static SENDER: Mutex<(Option<Sender<Update>>, Option<Instant>)> = Mutex::new((None, None));
const RETRY: Duration = Duration::from_secs(2);

/// `app_id` is the desktop entry's id (`com.example.Notes` for `com.example.Notes.desktop`).
pub fn set_progress(_owner: Option<isize>, app_id: Option<&str>, progress: Progress) -> bool {
    let Some(id) = app_id.filter(|id| !id.is_empty()) else {
        return false;
    };
    let update = (format!("application://{id}.desktop"), progress.fraction());
    let Ok(mut slot) = SENDER.lock() else {
        return false;
    };
    let update = match slot.0.as_ref() {
        Some(tx) => match tx.send(update) {
            Ok(()) => return true,
            Err(failed) => failed.0,
        },
        None => update,
    };
    if slot.1.is_some_and(|at| at.elapsed() < RETRY) {
        return false;
    }
    slot.1 = Some(Instant::now());
    let (tx, rx) = channel();
    let started = std::thread::Builder::new()
        .name("sk-launcher-entry".into())
        .spawn(move || async_io::block_on(publish(rx)));
    if started.is_err() {
        slot.0 = None;
        return false;
    }
    let sent = tx.send(update).is_ok();
    slot.0 = Some(tx);
    sent
}

/// One session-bus connection for the life of the process: a dock drops the entry when its sender leaves the bus.
async fn publish(rx: Receiver<Update>) {
    let Ok(bus) = zbus::Connection::session().await else {
        return;
    };
    while let Ok(mut update) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            update = newer;
        }
        let (uri, fraction) = update;
        let mut props: HashMap<&str, Variant<'_>> = HashMap::new();
        props.insert("progress", Variant::from(fraction.unwrap_or(0.0)));
        props.insert("progress-visible", Variant::from(fraction.is_some()));
        let _ = bus
            .emit_signal(
                None::<&str>,
                "/com/skathi/LauncherEntry",
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(uri.as_str(), props),
            )
            .await;
    }
}
