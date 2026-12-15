use super::HoldError;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

type Guard = Box<dyn Send>;
type Create = Box<dyn Fn() -> Option<Guard> + Send>;

struct Window {
    create: Create,
    inhibitor: Option<Guard>,
}

#[derive(Default)]
struct State {
    next: u64,
    holds: usize,
    windows: BTreeMap<u64, Window>,
}

#[derive(Clone, Default)]
pub(super) struct Windows(Arc<Mutex<State>>);

pub(super) static WINDOWS: LazyLock<Windows> = LazyLock::new(Windows::default);

/// Registers a Wayland surface until the window drops the returned guard.
pub fn register_window(create: Create) -> Guard {
    Box::new(WINDOWS.register(create))
}

impl Windows {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn register(&self, create: Create) -> Registration {
        let mut state = self.lock();
        let inhibitor = if state.holds > 0 { create() } else { None };
        let id = state.next;
        state.next += 1;
        state.windows.insert(id, Window { create, inhibitor });
        Registration(self.clone(), id)
    }

    pub(super) fn inhibit(&self) -> Result<Display, HoldError> {
        let mut state = self.lock();
        for window in state.windows.values_mut() {
            if window.inhibitor.is_none() {
                window.inhibitor = (window.create)();
            }
        }
        if state.windows.values().all(|w| w.inhibitor.is_none()) {
            return Err(HoldError::Unsupported);
        }
        state.holds += 1;
        Ok(Display(self.clone()))
    }
}

pub(super) struct Registration(Windows, u64);

impl Drop for Registration {
    fn drop(&mut self) {
        self.0.lock().windows.remove(&self.1);
    }
}

pub(super) struct Display(Windows);

impl Drop for Display {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.holds -= 1;
        if state.holds == 0 {
            for window in state.windows.values_mut() {
                window.inhibitor.take();
            }
        }
    }
}
