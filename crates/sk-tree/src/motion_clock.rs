//! The time CSS animations and transitions are drawn at.

use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static STEPPED: Cell<Option<(Duration, Instant)>> = const { Cell::new(None) };
    /// Where stepping ended: motions rest there until the clock is past it, and never go back.
    static REACHED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn now() -> Instant {
    if let Some((_, stepped)) = STEPPED.get() {
        return stepped;
    }
    let now = Instant::now();
    match REACHED.get() {
        Some(reached) if reached > now => reached,
        _ => now,
    }
}

/// Moves on by `step` in every frame, whatever time passes; `None` follows the clock again.
pub fn set_step(step: Option<Duration>) {
    let now = now();
    REACHED.set(Some(now));
    STEPPED.set(step.map(|step| (step, now)));
}

/// A frame begins: called once for every run of the `requestAnimationFrame` callbacks, and for no other pump.
pub fn tick() {
    STEPPED.set(STEPPED.get().map(|(step, at)| (step, at + step)));
}
