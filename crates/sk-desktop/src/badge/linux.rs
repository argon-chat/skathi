//! The progress bar as the Unity launcher entry's (`com.canonical.Unity.LauncherEntry`), which KDE's
//! task manager, Dash to Dock and Plank draw on the app's icon. A dock that does not listen shows nothing.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use zbus::Variant;

use super::Progress;

type Update = (String, Option<f64>);

static SENDER: OnceLock<Mutex<Option<Sender<Update>>>> = OnceLock::new();

/// `app_id` is the desktop entry's id (`com.example.Notes` for `com.example.Notes.desktop`).
pub fn set_progress(_owner: Option<isize>, app_id: Option<&str>, progress: Progress) -> bool {
    let Some(id) = app_id.filter(|id| !id.is_empty()) else {
        return false;
    };
    let update = (format!("application://{id}.desktop"), progress.fraction());
    let slot = SENDER.get_or_init(|| {
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("sk-launcher-entry".into())
            .spawn(move || async_io::block_on(publish(rx)));
        Mutex::new(started.ok().map(|_| tx))
    });
    let Ok(sender) = slot.lock() else {
        return false;
    };
    sender.as_ref().is_some_and(|tx| tx.send(update).is_ok())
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
