use std::sync::{Arc, Mutex};

use sk_tree::surface::{surface, SurfaceEvent};

// In a process of its own: a device change reaches every surface there is.
#[test]
fn each_surface_hears_one_loss_and_one_new_device_per_replacement() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let _watches = ["a", "b"].map(|name| {
        let sink = events.clone();
        surface(name).on_change(move |s, event| {
            sink.lock().unwrap().push((s.name().to_owned(), event));
        })
    });
    let heard = |name: &str| -> Vec<SurfaceEvent> {
        let events = events.lock().unwrap();
        events
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, e)| *e)
            .collect()
    };
    let replaced = [SurfaceEvent::DeviceLost, SurfaceEvent::DeviceReady];

    #[cfg(windows)]
    {
        sk_tree::surface_device_removed();
        sk_tree::surface_device_removed();
        for name in ["a", "b"] {
            assert_eq!(heard(name), [SurfaceEvent::DeviceLost]);
        }
        sk_tree::surface_device_changed();
        for name in ["a", "b"] {
            assert_eq!(heard(name), replaced);
        }
        events.lock().unwrap().clear();
    }

    sk_tree::surface_device_changed();
    for name in ["a", "b"] {
        assert_eq!(heard(name), replaced);
    }
}
