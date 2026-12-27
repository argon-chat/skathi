//! The time CSS animations and transitions are drawn at.

use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static STEPPED: Cell<Option<(Duration, Instant)>> = const { Cell::new(None) };
}

pub(crate) fn now() -> Instant {
    STEPPED
        .get()
        .map_or_else(Instant::now, |(_, stepped)| stepped)
}

/// Moves on by `step` in every frame, whatever time passes; `None` follows the clock again.
pub fn set_step(step: Option<Duration>) {
    STEPPED.set(step.map(|step| (step, now())));
}

pub(crate) fn tick() {
    STEPPED.set(STEPPED.get().map(|(step, at)| (step, at + step)));
}
