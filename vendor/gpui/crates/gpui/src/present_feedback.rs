//! vue-native fork: when each window present reached the screen, for an embedder that times its
//! own frames against the display.
//!
//! While somebody needs feedback, a platform that reports it calls [`present_queued`] on the
//! presenting thread for each present, then [`present_resolved`] once for that present, in present
//! order per window. Times are the platform's monotonic clock in nanoseconds: QPC on Windows,
//! `mach_absolute_time` on macOS.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Instant;

/// What became of a window present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentOutcome {
    /// First shown on a refresh.
    Displayed {
        /// When that refresh began.
        at_ns: u64,
        /// Its distance from the refresh before; the nominal period where that was not seen.
        refresh_ns: u64,
        /// How `at_ns` is known.
        timing: PresentTiming,
    },
    /// Replaced by a later present, or dropped with its swap chain, before any refresh showed it.
    Discarded,
}

/// How the time of a displayed present is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PresentTiming {
    /// The system measured it.
    Exact,
    /// Within a refresh either way, for this reason.
    Estimated(EstimateReason),
}

impl PresentTiming {
    /// Whether the system measured the time.
    pub fn is_exact(self) -> bool {
        self == Self::Exact
    }
}

/// Why the time of a displayed present is an estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EstimateReason {
    /// The window could not be seen: covered by other windows, minimized, hidden, or on another
    /// desktop. The system shows no frame of such a window; the time is when it would have.
    NotVisible,
    /// The system gave no statistics for the present.
    NoStatistics,
    /// The present was ready as the compositor began a frame, and nothing told whether that frame
    /// or the next one took it.
    Undecided,
    /// The system noted the time only once a later frame was shown.
    NotedLate,
}

/// What is known of a resolved present besides its outcome.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentContext {
    /// The gpui window's ID, as `WindowId::as_u64` gives it; 0 where it is not known.
    pub window_id: u64,
    /// Refreshes between the present shown before and this one that could have shown a new frame,
    /// counted from when the window wanted one. A window with nothing new to show misses none, and
    /// neither does one that was not on screen.
    pub missed: u32,
}

/// Hears window presents; see the module docs. Feedback is shared: a listener can hear of a
/// present it did not see queued, from before its [`PresentWatch::need`].
pub trait PresentListener: Send + Sync {
    /// On the presenting thread, after the present was queued and before it can be resolved.
    /// `window` is the native handle: the HWND on Windows, the view's `CAMetalLayer` on macOS.
    fn queued(&self, window: u64, present: u64);
    /// Once per queued present, in present order per window.
    fn resolved(&self, window: u64, present: u64, outcome: PresentOutcome, context: PresentContext);
    /// On Windows, once per refresh while something waits for it, after that refresh's
    /// [`Self::resolved`] calls: from the vsync thread, after it asked the windows to paint, or
    /// with [`set_feedback_after_composition`] from a thread of its own.
    fn refresh(&self) {}
}

/// What a listener needs of the platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum FeedbackNeed {
    /// Nothing: it hears nothing.
    #[default]
    None,
    /// The outcomes of presents. A window that presents none costs nothing.
    Presents,
    /// Also [`PresentListener::refresh`] every refresh on Windows, whether anything is presented
    /// or not: the vsync thread then never sleeps.
    EveryRefresh,
}

struct Watcher {
    listener: Arc<dyn PresentListener>,
    need: AtomicU8,
}

static WATCHERS: RwLock<Vec<Arc<Watcher>>> = RwLock::new(Vec::new());
/// How many watchers need at least [`FeedbackNeed::Presents`], and how many every refresh.
static NEEDS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static AFTER_COMPOSITION: AtomicBool = AtomicBool::new(false);
static WAKER: OnceLock<fn()> = OnceLock::new();

/// A listener's place; dropping it takes the listener out.
pub struct PresentWatch(Arc<Watcher>);

/// Installs a listener. It hears nothing until it [needs](PresentWatch::need) to.
pub fn watch_presents(listener: Arc<dyn PresentListener>) -> PresentWatch {
    let watcher = Arc::new(Watcher {
        listener,
        need: AtomicU8::new(0),
    });
    let mut watchers = WATCHERS.write().unwrap_or_else(|e| e.into_inner());
    watchers.push(watcher.clone());
    PresentWatch(watcher)
}

impl PresentWatch {
    /// What this listener needs from now on, whatever the others do.
    pub fn need(&self, need: FeedbackNeed) {
        let before = self.0.need.swap(need as u8, Ordering::AcqRel);
        for (level, count) in (1..).zip(&NEEDS) {
            match (before >= level, need as u8 >= level) {
                (false, true) => {
                    if count.fetch_add(1, Ordering::AcqRel) == 0
                        && let Some(wake) = WAKER.get()
                    {
                        wake();
                    }
                }
                (true, false) => {
                    if count.fetch_sub(1, Ordering::AcqRel) == 1 && level == 1 {
                        let mut tracks = tracks();
                        // Another listener can have come, and presents with it.
                        if !present_feedback_wanted() {
                            tracks.clear();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl Drop for PresentWatch {
    fn drop(&mut self) {
        self.need(FeedbackNeed::None);
        let mut watchers = WATCHERS.write().unwrap_or_else(|e| e.into_inner());
        watchers.retain(|w| !Arc::ptr_eq(w, &self.0));
    }
}

/// Whether presents are to be tracked for some listener.
pub fn present_feedback_wanted() -> bool {
    NEEDS[0].load(Ordering::Acquire) > 0
}

/// Whether some listener waits for [`PresentListener::refresh`] itself.
pub fn every_refresh_wanted() -> bool {
    NEEDS[1].load(Ordering::Acquire) > 0
}

/// On Windows, reads each refresh's feedback once the compositor has finished that refresh: more
/// outcomes are exact (each says whether it is), and no present misses its refresh to another
/// application's update, but every present is shown a refresh later. Off by default.
pub fn set_feedback_after_composition(on: bool) {
    AFTER_COMPOSITION.store(on, Ordering::Release);
}

/// Whether [`set_feedback_after_composition`] is on.
pub fn feedback_after_composition() -> bool {
    AFTER_COMPOSITION.load(Ordering::Acquire)
}

/// For a platform: called when feedback becomes wanted, to wake a sleeping vsync thread.
pub fn set_present_feedback_waker(wake: fn()) {
    let _ = WAKER.set(wake);
}

/// Calls the listeners that need feedback, outside any lock: they may add or drop watches.
fn tell(f: impl Fn(&dyn PresentListener)) {
    let watchers = WATCHERS.read().unwrap_or_else(|e| e.into_inner()).clone();
    for watcher in watchers {
        if watcher.need.load(Ordering::Acquire) > 0 {
            f(&*watcher.listener);
        }
    }
}

static NUMBER: AtomicU64 = AtomicU64::new(0);

/// For a platform: the number of a new present. No other present has it, whatever its window or
/// swap chain.
pub fn next_present() -> u64 {
    NUMBER.fetch_add(1, Ordering::AcqRel) + 1
}

/// The number [`next_present`] gave last.
pub fn last_present() -> u64 {
    NUMBER.load(Ordering::Acquire)
}

/// For a platform: `window` queued `present` at `at_ns`, on the presenting thread.
pub fn present_queued(window: u64, present: u64, at_ns: u64) {
    let (window_id, since) = PRESENTING.take();
    let wanted = since.map(|at| at_ns.saturating_sub(at.elapsed().as_nanos() as u64));
    let mut tracks = tracks();
    let track = tracks.entry(window).or_default();
    if window_id != 0 {
        track.window_id = window_id;
    }
    track.queued.push_back(Queued {
        present,
        at: at_ns,
        wanted: wanted.unwrap_or(at_ns),
        rested: false,
    });
    drop(tracks);
    tell(|l| l.queued(window, present));
}

static REPORTING: Mutex<()> = Mutex::new(());

/// For a platform: held from settling presents until [`present_resolved`] was called for each, and
/// around [`presents_ended`], so that a window's outcomes are told in present order. A platform's
/// own locks are taken after it. Listeners run under it.
pub fn reporting() -> MutexGuard<'static, ()> {
    REPORTING.lock().unwrap_or_else(|e| e.into_inner())
}

/// For a platform: what became of `present`. One that does not wait for its outcome any more,
/// such as after [`presents_ended`], is ignored.
pub fn present_resolved(window: u64, present: u64, outcome: PresentOutcome) {
    let context = tracks()
        .get_mut(&window)
        .and_then(|track| track.resolve(present, outcome));
    if let Some(context) = context {
        tell(|l| l.resolved(window, present, outcome, context));
    }
}

/// For a platform: see [`PresentListener::refresh`].
pub fn presents_refreshed() {
    tell(|l| l.refresh());
}

/// For a platform: `window` presents no more under this handle, or its swap chain is gone. The
/// presents that wait are discarded.
pub fn presents_ended(window: u64) {
    let Some(track) = tracks().remove(&window) else {
        return;
    };
    let context = PresentContext {
        window_id: track.window_id,
        missed: 0,
    };
    for queued in track.queued {
        tell(|l| l.resolved(window, queued.present, PresentOutcome::Discarded, context));
    }
}

/// [`presents_ended`] for every window: the app quits, and the platform may report no more.
pub fn all_presents_ended() {
    let _reporting = reporting();
    let windows: Vec<u64> = tracks().keys().copied().collect();
    for window in windows {
        presents_ended(window);
    }
}

/// For a platform: the system slept, so no window missed the refreshes since its last frame.
pub fn presents_slept() {
    tracks().values_mut().for_each(Track::rest);
}

/// The window `window_id` is not on screen: it misses nothing until it shows a frame again.
pub(crate) fn window_rests(window_id: u64) {
    if present_feedback_wanted() {
        let mut tracks = tracks();
        let own = tracks.values_mut().filter(|t| t.window_id == window_id);
        own.for_each(Track::rest);
    }
}

struct Queued {
    present: u64,
    at: u64,
    /// Since when the window wanted this frame.
    wanted: u64,
    /// The window left the screen after this frame.
    rested: bool,
}

/// Presents whose latency is remembered.
const KEPT_LATENCIES: usize = 16;

#[derive(Default)]
struct Track {
    window_id: u64,
    queued: VecDeque<Queued>,
    /// When the last present shown was shown, and when it was queued.
    last: Option<(u64, u64)>,
    /// Since when a frame was wanted that no refresh showed.
    owed: Option<u64>,
    /// How many refreshes after the vblank its tick followed each of the last presents was shown.
    latencies: VecDeque<u64>,
}

static TRACKS: Mutex<Option<HashMap<u64, Track>>> = Mutex::new(None);

struct Tracks(MutexGuard<'static, Option<HashMap<u64, Track>>>);

impl std::ops::Deref for Tracks {
    type Target = HashMap<u64, Track>;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("made by tracks()")
    }
}

impl std::ops::DerefMut for Tracks {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("made by tracks()")
    }
}

fn tracks() -> Tracks {
    let mut tracks = TRACKS.lock().unwrap_or_else(|e| e.into_inner());
    tracks.get_or_insert_default();
    Tracks(tracks)
}

impl Track {
    /// The next frame shown is as the window's first.
    fn rest(&mut self) {
        self.last = None;
        self.owed = None;
        self.queued.iter_mut().for_each(|q| q.rested = true);
    }

    /// `None` when `present` does not wait.
    fn resolve(&mut self, present: u64, outcome: PresentOutcome) -> Option<PresentContext> {
        let mut own = None;
        while let Some(queued) = self.queued.pop_front_if(|q| q.present <= present) {
            let owed = self.owed.get_or_insert(queued.wanted);
            *owed = queued.wanted.min(*owed);
            own = Some(queued);
        }
        let own = own.filter(|q| q.present == present)?;
        let missed = match outcome {
            PresentOutcome::Displayed {
                timing: PresentTiming::Estimated(EstimateReason::NotVisible),
                ..
            } => {
                self.last = None;
                self.owed = None;
                0
            }
            PresentOutcome::Displayed {
                at_ns, refresh_ns, ..
            } => self.shown(&own, at_ns, refresh_ns),
            PresentOutcome::Discarded => 0,
        };
        if own.rested {
            self.last = None;
            self.owed = None;
        }
        Some(PresentContext {
            window_id: self.window_id,
            missed,
        })
    }

    fn shown(&mut self, own: &Queued, at: u64, refresh: u64) -> u32 {
        let wanted = self.owed.take().unwrap_or(own.wanted);
        let last = self.last.replace((at, own.at));
        if refresh == 0 {
            return 0;
        }
        self.latencies
            .push_back(at.saturating_sub(own.at).div_ceil(refresh).max(1));
        if self.latencies.len() > KEPT_LATENCIES {
            self.latencies.pop_front();
        }
        let Some((last_at, last_queued)) = last else {
            return 0;
        };
        let steps = (at.saturating_sub(last_at) + refresh / 2) / refresh;
        let between = steps.saturating_sub(1);
        if wanted <= last_queued {
            return between as u32;
        }
        // Wanted since then: the frame of the next refresh could have shown it, as many refreshes
        // later as this window's presents take at best.
        let best = self.latencies.iter().copied().min().unwrap_or(1);
        let since = at.saturating_sub(wanted) / refresh;
        since.saturating_sub(best).min(between) as u32
    }
}

thread_local! {
    /// The window whose platform draw runs, and since when it wanted the frame.
    static PRESENTING: Cell<(u64, Option<Instant>)> = const { Cell::new((0, None)) };
}

/// Since when a window has wanted a new frame, while feedback is wanted.
#[derive(Default)]
pub(crate) struct FrameWant {
    /// Something it shows changed.
    changed: Cell<Option<Instant>>,
    /// It said the next frame will differ ([`crate::Window::want_frame`]).
    next: Cell<Option<Instant>>,
    /// `next` as the running frame request found it.
    now: Cell<Option<Instant>>,
}

impl FrameWant {
    pub(crate) fn changed(&self) {
        Self::note(&self.changed);
    }

    pub(crate) fn next(&self) {
        Self::note(&self.next);
    }

    /// [`Self::next`], from now on unless something changed already: a window that shows none of
    /// what goes on misses none of it.
    pub(crate) fn next_unless_still(&self) {
        if self.changed.get().is_none() {
            self.next.set(None);
        }
        self.next();
    }

    fn note(since: &Cell<Option<Instant>>) {
        if present_feedback_wanted() && since.get().is_none() {
            since.set(Some(Instant::now()));
        }
    }

    /// A frame request is served: what the window wanted before is for this frame.
    pub(crate) fn begin(&self) {
        self.now.set(self.next.take());
    }

    /// A frame limit put the frame off, or no frame would be seen, so the refreshes until then
    /// are not wanted.
    pub(crate) fn put_off(&self) {
        self.changed.set(None);
        self.next.set(None);
        self.now.set(None);
    }

    /// Before the platform draws and presents the frame of the window `window_id`.
    pub(crate) fn presenting(&self, window_id: u64) {
        let since = [self.changed.take(), self.now.take()];
        PRESENTING.set((window_id, since.into_iter().flatten().min()));
    }
}

/// The refresh grid of the display the platform's vsync thread waits on, measured from its waits:
/// a vblank and the period, in the platform's monotonic clock in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VBlankClock {
    /// A vblank, not necessarily the latest.
    pub vblank_ns: u64,
    /// The measured distance between vblanks.
    pub period_ns: u64,
}

static CLOCK: Mutex<Option<VBlankClock>> = Mutex::new(None);

/// For a platform: the vsync thread's latest measure of its display's vblanks.
pub fn set_vblank_clock(clock: Option<VBlankClock>) {
    *CLOCK.lock().unwrap_or_else(|e| e.into_inner()) = clock;
}

/// The vsync thread's display's vblanks, where the platform measures them (Windows).
pub fn vblank_clock() -> Option<VBlankClock> {
    *CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const R: u64 = 1_000;

    /// A window whose tick runs right after each vblank and whose presents are shown two later.
    #[derive(Default)]
    struct Run {
        track: Track,
        present: u64,
    }

    impl Run {
        fn queue(&mut self, at: u64, wanted: u64) -> u64 {
            self.present += 1;
            let present = self.present;
            self.track.queued.push_back(Queued {
                present,
                at,
                wanted,
                rested: false,
            });
            present
        }

        fn show(&mut self, present: u64, refresh: u64) -> u32 {
            self.show_as(present, refresh, PresentTiming::Exact)
        }

        fn show_as(&mut self, present: u64, refresh: u64, timing: PresentTiming) -> u32 {
            let outcome = PresentOutcome::Displayed {
                at_ns: refresh * R,
                refresh_ns: R,
                timing,
            };
            self.track.resolve(present, outcome).unwrap().missed
        }
    }

    /// What listeners need is one count for the process, so the tests that need something take turns.
    static NEEDY: Mutex<()> = Mutex::new(());

    struct Deaf;

    impl PresentListener for Deaf {
        fn queued(&self, _: u64, _: u64) {}
        fn resolved(&self, _: u64, _: u64, _: PresentOutcome, _: PresentContext) {}
    }

    #[test]
    fn a_listener_that_needs_nothing_leaves_the_others_theirs() {
        let _turn = NEEDY.lock().unwrap_or_else(|e| e.into_inner());
        let (own, other) = (
            watch_presents(Arc::new(Deaf)),
            watch_presents(Arc::new(Deaf)),
        );
        own.need(FeedbackNeed::Presents);
        other.need(FeedbackNeed::EveryRefresh);
        assert!(present_feedback_wanted() && every_refresh_wanted());
        other.need(FeedbackNeed::None);
        assert!(present_feedback_wanted() && !every_refresh_wanted());
        drop(own);
        assert!(!present_feedback_wanted());
    }

    #[test]
    fn an_animation_misses_each_refresh_that_repeats_its_last_frame() {
        let mut run = Run::default();
        let first = run.queue(100, 100);
        assert_eq!(run.show(first, 2), 0);
        let on_time = run.queue(R + 100, 50);
        assert_eq!(run.show(on_time, 3), 0);
        let late = run.queue(4 * R + 100, R + 50);
        assert_eq!(run.show(late, 6), 2);
    }

    #[test]
    fn a_frame_replaced_before_its_refresh_leaves_the_refresh_it_was_for_missed() {
        let mut run = Run::default();
        let first = run.queue(100, 100);
        run.show(first, 2);
        let replaced = run.queue(R + 100, 50);
        let next = run.queue(2 * R + 100, R + 50);
        run.track.resolve(replaced, PresentOutcome::Discarded);
        assert_eq!(run.show(next, 4), 1);
    }

    #[test]
    fn a_resting_window_misses_nothing_until_it_wants_a_frame() {
        let mut run = Run::default();
        let first = run.queue(100, 100);
        run.show(first, 2);
        // Changed in the middle of refresh 49: ticked on 50, shown on 52.
        let next = run.queue(50 * R + 100, 49 * R + 500);
        assert_eq!(run.show(next, 52), 0);
        // The same, but the UI thread came to it three refreshes late.
        let next = run.queue(103 * R + 100, 99 * R + 500);
        assert_eq!(run.show(next, 105), 3);
    }

    #[test]
    fn a_window_that_was_off_screen_missed_none_of_that_time() {
        let mut run = Run::default();
        let first = run.queue(100, 100);
        run.show(first, 2);
        // Presented just before the window was minimised, and told of after it.
        let last = run.queue(R + 100, 50);
        run.track.rest();
        run.show(last, 3);
        // A timer changed the page meanwhile.
        let restored = run.queue(900 * R + 100, 40 * R);
        assert_eq!(run.show(restored, 902), 0);
        let late = run.queue(903 * R + 100, 901 * R);
        assert_eq!(run.show(late, 905), 2);
    }

    #[test]
    fn a_window_uncovered_after_a_stall_missed_none_of_it() {
        let mut run = Run::default();
        let first = run.queue(100, 100);
        run.show(first, 2);
        let covered = run.queue(R + 100, 50);
        let unseen = PresentTiming::Estimated(EstimateReason::NotVisible);
        assert_eq!(run.show_as(covered, 9, unseen), 0);
        let uncovered = run.queue(50 * R + 100, 2 * R);
        assert_eq!(run.show(uncovered, 52), 0);
    }

    #[test]
    fn a_window_that_shows_nothing_of_an_animation_wants_no_frame_for_it() {
        let _turn = NEEDY.lock().unwrap_or_else(|e| e.into_inner());
        let watch = watch_presents(Arc::new(Deaf));
        watch.need(FeedbackNeed::Presents);
        let want = FrameWant::default();
        let long_ago = Instant::now().checked_sub(Duration::from_secs(1));
        want.next.set(long_ago);
        want.next_unless_still();
        assert!(want.next.get() > long_ago);
        // The frame after a stall changed the window, which wanted it since before the stall.
        want.next.set(long_ago);
        want.changed();
        want.next_unless_still();
        assert_eq!(want.next.get(), long_ago);
    }

    #[test]
    fn the_app_ends_after_the_outcomes_that_are_being_told() {
        let _turn = NEEDY.lock().unwrap_or_else(|e| e.into_inner());
        let heard = Arc::new(Heard::default());
        let watch = watch_presents(heard.clone());
        watch.need(FeedbackNeed::Presents);
        let (settled, waiting) = (next_present(), next_present());
        present_queued(ENDS, settled, 5);
        present_queued(ENDS, waiting, 6);
        let told = reporting();
        let ends = std::thread::spawn(all_presents_ended);
        std::thread::sleep(Duration::from_millis(50));
        let shown = PresentOutcome::Displayed {
            at_ns: 7,
            refresh_ns: R,
            timing: PresentTiming::Exact,
        };
        present_resolved(ENDS, settled, shown);
        drop(told);
        ends.join().unwrap();
        let heard = heard.0.lock().unwrap();
        assert_eq!(
            *heard,
            [(settled, shown), (waiting, PresentOutcome::Discarded)]
        );
    }

    #[derive(Default)]
    struct Heard(Mutex<Vec<(u64, PresentOutcome)>>);

    impl PresentListener for Heard {
        fn queued(&self, _: u64, _: u64) {}
        fn resolved(&self, window: u64, present: u64, outcome: PresentOutcome, _: PresentContext) {
            if window == ENDS {
                self.0.lock().unwrap().push((present, outcome));
            }
        }
    }

    const ENDS: u64 = 0xe4d5;

    #[test]
    fn a_present_of_a_window_that_ended_is_discarded_once() {
        let _turn = NEEDY.lock().unwrap_or_else(|e| e.into_inner());
        let heard = Arc::new(Heard::default());
        let watch = watch_presents(heard.clone());
        watch.need(FeedbackNeed::Presents);
        let present = next_present();
        present_queued(ENDS, present, 5);
        presents_ended(ENDS);
        // Its handler runs late, after another window took the handle.
        let next = next_present();
        present_queued(ENDS, next, 6);
        let shown = PresentOutcome::Displayed {
            at_ns: 7,
            refresh_ns: R,
            timing: PresentTiming::Exact,
        };
        present_resolved(ENDS, present, shown);
        present_resolved(ENDS, next, shown);
        let heard = heard.0.lock().unwrap();
        assert_eq!(
            *heard,
            [(present, PresentOutcome::Discarded), (next, shown)]
        );
    }
}
