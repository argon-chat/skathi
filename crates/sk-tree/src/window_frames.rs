//! When the frames of the app's windows reached the screen, for the embedding program.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::present_feedback::{
    watch_presents, FeedbackNeed, PresentContext, PresentListener, PresentOutcome, PresentWatch,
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
        /// Counts up with each frame of the window.
        frame: u64,
        shown_at: u64,
        /// That refresh's distance from the one before.
        refresh_interval: Duration,
        /// Refreshes since the frame shown before it that repeated that one though the window
        /// wanted to draw. A window with nothing new to show misses none.
        missed: u32,
        /// Whether `shown_at` was measured, or why not.
        timing: PresentTiming,
    },
    /// The frame never reached the screen: the next one replaced it first, or the window closed.
    #[non_exhaustive]
    Dropped { window: u64, frame: u64 },
}

/// Keeps [`on_window_frame`]'s callback; dropping it ends the reports.
pub struct WindowFrameWatch {
    _presents: PresentWatch,
}

type Callback = Box<dyn FnMut(WindowFrameEvent) + Send>;

#[derive(Default)]
struct Told {
    /// The first present of each window queued since the watch began: older ones are not reported.
    first: HashMap<u64, u64>,
    #[cfg_attr(not(windows), allow(dead_code))]
    events: Vec<WindowFrameEvent>,
}

struct Listener {
    told: Mutex<Told>,
    callback: Mutex<Callback>,
}

/// Calls `callback` with each frame the app's windows present from now on.
pub fn on_window_frame(
    callback: impl FnMut(WindowFrameEvent) + Send + 'static,
) -> WindowFrameWatch {
    let presents = watch_presents(Arc::new(Listener {
        told: Mutex::default(),
        callback: Mutex::new(Box::new(callback)),
    }));
    presents.need(FeedbackNeed::Presents);
    WindowFrameWatch {
        _presents: presents,
    }
}

impl PresentListener for Listener {
    fn queued(&self, window: u64, present: u64) {
        lock(&self.told).first.entry(window).or_insert(present);
    }

    fn resolved(
        &self,
        window: u64,
        present: u64,
        outcome: PresentOutcome,
        context: PresentContext,
    ) {
        let mut told = lock(&self.told);
        if told.first.get(&window).is_none_or(|&first| present < first) {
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
        // The presenting thread resolves some; `refresh` runs on another.
        #[cfg(windows)]
        told.events.push(event);
        #[cfg(not(windows))]
        {
            drop(told);
            lock(&self.callback)(event);
        }
    }

    #[cfg(windows)]
    fn refresh(&self) {
        let mut callback = lock(&self.callback);
        let events = std::mem::take(&mut lock(&self.told).events);
        for event in events {
            callback(event);
        }
    }
}
