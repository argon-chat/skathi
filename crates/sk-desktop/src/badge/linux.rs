//! The progress bar as the Unity launcher entry's (`com.canonical.Unity.LauncherEntry`), which KDE's
//! task manager, Dash to Dock and Plank draw on the app's icon. A dock that does not listen shows nothing.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

use zbus::Variant;

use super::Progress;

type Update = (String, Option<f64>);

static SENDER: Mutex<Option<Sender<Update>>> = Mutex::new(None);

/// `app_id` is the desktop entry's id (`com.example.Notes` for `com.example.Notes.desktop`).
pub fn set_progress(_owner: Option<isize>, app_id: Option<&str>, progress: Progress) -> bool {
    let Some(id) = app_id.filter(|id| !id.is_empty()) else {
        return false;
    };
    let update = (format!("application://{id}.desktop"), progress.fraction());
    let Ok(mut slot) = SENDER.lock() else {
        return false;
    };
    // A publisher that could not reach the session bus has gone; the next update starts another.
    let update = match slot.as_ref() {
        Some(tx) => match tx.send(update) {
            Ok(()) => return true,
            Err(failed) => failed.0,
        },
        None => update,
    };
    let (tx, rx) = channel();
    let started = std::thread::Builder::new()
        .name("sk-launcher-entry".into())
        .spawn(move || async_io::block_on(publish(rx)));
    if started.is_err() {
        *slot = None;
        return false;
    }
    let sent = tx.send(update).is_ok();
    *slot = Some(tx);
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
