//! The time CSS animations and transitions are drawn at.

use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static STEPPED: Cell<Option<(Duration, Instant)>> = const { Cell::new(None) };
    /// When stepping ended and the motion time it had reached, from which motions go on.
    static RESUMED: Cell<Option<(Instant, Instant)>> = const { Cell::new(None) };
}

pub(crate) fn now() -> Instant {
    if let Some((_, stepped)) = STEPPED.get() {
        return stepped;
    }
    match RESUMED.get() {
        Some((at, reached)) => reached + at.elapsed(),
        None => Instant::now(),
    }
}

/// Moves on by `step` in every frame, whatever time passes; `None` goes on from there in real time.
pub fn set_step(step: Option<Duration>) {
    let now = now();
    RESUMED.set(Some((Instant::now(), now)));
    STEPPED.set(step.map(|step| (step, now)));
    crate::tree::keep_script_time();
}

/// The motion time of `at`, a moment in the past.
pub(crate) fn of(at: Instant) -> Instant {
    now().checked_sub(at.elapsed()).unwrap_or(at)
}

/// A frame begins: called once for every run of the `requestAnimationFrame` callbacks, and for no other pump.
pub fn tick() {
    if let Some((step, at)) = STEPPED.get() {
        STEPPED.set(Some((step, at + step)));
        crate::tree::keep_script_time();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motions_go_on_at_once_when_stepping_ends() {
        let before = now();
        set_step(Some(Duration::from_secs(60)));
        tick();
        let stepped = now();
        assert!(stepped >= before + Duration::from_secs(60));
        set_step(None);
        std::thread::sleep(Duration::from_millis(2));
        assert!(now() > stepped);
        assert!(now() < stepped + Duration::from_secs(60));
    }
}
