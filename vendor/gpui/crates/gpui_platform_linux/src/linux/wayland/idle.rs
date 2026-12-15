use super::{Globals, WaylandClientStatePtr};
use std::sync::OnceLock;
use wayland_client::{Proxy, QueueHandle, delegate_noop, protocol::wl_surface::WlSurface};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};

pub(super) type Manager = ZwpIdleInhibitManagerV1;
delegate_noop!(WaylandClientStatePtr: ignore ZwpIdleInhibitManagerV1);
delegate_noop!(WaylandClientStatePtr: ignore ZwpIdleInhibitorV1);

type Guard = Box<dyn Send>;
type Register = fn(Box<dyn Fn() -> Option<Guard> + Send>) -> Guard;
static REGISTER: OnceLock<Register> = OnceLock::new();

/// Supplies an inhibitor factory for each supported surface. The returned guard lives with the window.
pub fn on_wayland_surface(register: Register) {
    let _ = REGISTER.set(register);
}

pub(super) fn register(globals: &Globals, surface: &WlSurface) -> Option<Guard> {
    let register = REGISTER.get()?;
    let manager = globals.idle_inhibit_manager.clone()?;
    let surface = surface.clone();
    let queue = globals.qh.clone();
    Some(register(Box::new(move || {
        Some(Box::new(Inhibitor::new(&manager, &surface, &queue)?))
    })))
}

struct Inhibitor(ZwpIdleInhibitorV1);

impl Inhibitor {
    fn new(
        manager: &Manager,
        surface: &WlSurface,
        queue: &QueueHandle<WaylandClientStatePtr>,
    ) -> Option<Self> {
        if !manager.is_alive() || !surface.is_alive() {
            return None;
        }
        let inhibitor = manager.create_inhibitor(surface, queue, ());
        if !inhibitor.is_alive() {
            return None;
        }
        let _ = inhibitor.backend().upgrade()?.flush();
        Some(Self(inhibitor))
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        self.0.destroy();
        if let Some(backend) = self.0.backend().upgrade() {
            let _ = backend.flush();
        }
    }
}

#[test]
#[ignore = "requires a Wayland compositor with idle-inhibit"]
fn idle_inhibitor_ends_with_the_guard() {
    use wayland_client::{
        Connection, globals::registry_queue_init, protocol::wl_compositor::WlCompositor,
    };

    let connection = Connection::connect_to_env().unwrap();
    let (globals, queue) = registry_queue_init::<WaylandClientStatePtr>(&connection).unwrap();
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=1, ()).unwrap();
    let manager: Manager = globals.bind(&qh, 1..=1, ()).unwrap();
    let surface = compositor.create_surface(&qh, ());
    let guard = Inhibitor::new(&manager, &surface, &qh).unwrap();
    let probe = guard.0.clone();
    connection.roundtrip().unwrap();
    assert!(probe.is_alive());
    drop(guard);
    connection.roundtrip().unwrap();
    assert!(!probe.is_alive());
    surface.destroy();
    manager.destroy();
}
