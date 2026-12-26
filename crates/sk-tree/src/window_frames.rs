//! When the frames of the app's windows reached the screen, for the embedding program.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use gpui::present_feedback::{
    last_present, watch_presents, FeedbackNeed, PresentContext, PresentListener, PresentOutcome,
    PresentWatch,
};
pub use gpui::present_feedback::{EstimateReason, PresentTiming};

use crate::surface::lock;

/// What became of a frame a window presented. Times are in the clock of `monotonic_ns`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowFrameEvent {
    /// The frame was first shown on the refresh that began at `shown_at`.
    #[non_exhaustive]
    Presented {
        /// The window's Skathi ID.
        window: u64,
        /// Grows with each frame of the window; other windows' frames take the numbers between.
        frame: u64,
        shown_at: u64,
        /// That refresh's distance from the one before.
        refresh_interval: Duration,
        /// Refreshes since the frame shown before it that repeated that one though the window
        /// wanted to draw. A window with nothing new to show misses none, nor does one that is not
        /// on screen.
        missed: u32,
        /// Whether `shown_at` was measured, or why not.
        timing: PresentTiming,
    },
    /// The frame never reached the screen: the next one replaced it first, the window closed, or
    /// the app quit.
    #[non_exhaustive]
    Dropped { window: u64, frame: u64 },
}

/// Keeps [`on_window_frame`]'s callback; dropping it ends the reports.
pub struct WindowFrameWatch {
    _presents: Option<PresentWatch>,
    live: Arc<AtomicBool>,
}

impl Drop for WindowFrameWatch {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
    }
}

enum Told {
    Frame(WindowFrameEvent),
    /// To be answered: what was told before it is handled.
    Drain(mpsc::Sender<()>),
}

struct Listener {
    /// Presents up to this one were made before the watch began.
    after: u64,
    events: mpsc::Sender<Told>,
}

static LISTENERS: Mutex<Vec<Weak<Listener>>> = Mutex::new(Vec::new());

/// Waits until every callback was called with the frames told so far, at most `limit`: the process
/// ends, and its threads with it.
pub fn drain(limit: Duration) {
    let until = Instant::now() + limit;
    let listeners = lock(&LISTENERS).clone();
    let drained: Vec<_> = listeners
        .iter()
        .filter_map(Weak::upgrade)
        .map(|listener| {
            let (done, drained) = mpsc::channel();
            let _ = listener.events.send(Told::Drain(done));
            drained
        })
        .collect();
    for drained in drained {
        // A callback that is not called any more took `done` with it, which ends the wait too.
        let _ = drained.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

/// Calls `callback`, on a thread of its own, with each frame the app's windows present from now on.
pub fn on_window_frame(
    mut callback: impl FnMut(WindowFrameEvent) + Send + 'static,
) -> WindowFrameWatch {
    let after = last_present();
    let (events, heard) = mpsc::channel();
    let live = Arc::new(AtomicBool::new(true));
    let watched = live.clone();
    let hear = move || {
        for told in heard {
            if !watched.load(Ordering::Acquire) {
                break;
            }
            let event = match told {
                Told::Frame(event) => event,
                Told::Drain(done) => {
                    let _ = done.send(());
                    continue;
                }
            };
            if catch_unwind(AssertUnwindSafe(|| callback(event))).is_err() {
                log::error!(
                    "the callback given to on_window_frame panicked: it is not called again"
                );
                break;
            }
        }
    };
    let thread = std::thread::Builder::new()
        .name("sk-window-frames".into())
        .spawn(hear);
    let presents = match thread {
        Ok(_) => {
            let listener = Arc::new(Listener { after, events });
            {
                let mut listeners = lock(&LISTENERS);
                listeners.retain(|l| l.strong_count() > 0);
                listeners.push(Arc::downgrade(&listener));
            }
            let presents = watch_presents(listener);
            presents.need(FeedbackNeed::Presents);
            Some(presents)
        }
        Err(e) => {
            log::error!("no window frame is reported: the thread for it did not start: {e}");
            None
        }
    };
    WindowFrameWatch {
        _presents: presents,
        live,
    }
}

impl PresentListener for Listener {
    fn queued(&self, _: u64, _: u64) {}

    fn resolved(&self, _: u64, present: u64, outcome: PresentOutcome, context: PresentContext) {
        if present <= self.after {
            return;
        }
        let event = match outcome {
            PresentOutcome::Displayed {
                at_ns,
                refresh_ns,
                timing,
            } => WindowFrameEvent::Presented {
                window: context.window_id,
                frame: present,
                shown_at: at_ns,
                refresh_interval: Duration::from_nanos(refresh_ns),
                missed: context.missed,
                timing,
            },
            PresentOutcome::Discarded => WindowFrameEvent::Dropped {
                window: context.window_id,
                frame: present,
            },
        };
        let _ = self.events.send(Told::Frame(event));
    }
}

#[cfg(test)]
mod tests {
    use gpui::present_feedback::{next_present, present_queued, presents_ended, reporting};

    use super::*;

    #[test]
    fn a_stuck_callback_keeps_neither_the_last_frames_of_the_others_nor_the_end() {
        const WINDOW: u64 = 0xd7a1;
        let (release, stuck) = mpsc::channel::<()>();
        let _stuck = on_window_frame(move |_| {
            let _ = stuck.recv();
        });
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let _slow = on_window_frame(move |event| {
            std::thread::sleep(Duration::from_millis(20));
            if let WindowFrameEvent::Dropped { frame, .. } = event {
                lock(&sink).push(frame);
            }
        });
        let frames: Vec<u64> = (0..5).map(|_| next_present()).collect();
        for frame in &frames {
            present_queued(WINDOW, *frame, 0);
        }
        {
            let _reporting = reporting();
            presents_ended(WINDOW);
        }
        let (ended, ends) = mpsc::channel();
        std::thread::spawn(move || {
            drain(Duration::from_secs(1));
            let _ = ended.send(());
        });
        assert!(ends.recv_timeout(Duration::from_secs(20)).is_ok());
        assert_eq!(*lock(&heard), frames);
        drop(release);
    }
}
