//! vue-native fork: which window presents reached the screen, and when (`gpui::present_feedback`).
//!
//! DWM takes a present into the first frame it starts after the present's GPU work, and Windows 11
//! tells when each of its frames started and which vblank of which display it was shown on
//! ([`crate::composed_frames`]). A present whose GPU work ended as a frame started may be in it or
//! in the next: the swap chain's statistics settle that where DWM composed the frame for the
//! primary display too, and so does DWM composing no further frame for the window's display.
//! Failing both, the present is estimated.
//!
//! Without DWM's frames (Windows 10), and while the window flips straight to its display on a plane
//! of its own and DWM's frames there are of other windows, the swap chain's frame statistics are
//! used alone. They name the last present shown (`PresentCount`, as `GetLastPresentCount` numbers
//! them) and the refresh it was first shown on (`PresentRefreshCount`), against a refresh and its
//! QPC time (`SyncRefreshCount`, `SyncQPCTime`). For a composed window those are the primary
//! display's refreshes, whichever display it is on, and are updated only when DWM composes for the
//! primary display, with the completion of its frame there. That tells the two kinds of window
//! apart; DXGI has no `IDXGISwapChainMedia`, which would, for a Direct3D 12 swap chain.
//!
//! Both are read every refresh while feedback is wanted: by the vsync thread, or
//! once DWM has composed the refresh (`set_feedback_after_composition`). DWM
//! discards a present superseded before its refresh, so a present older than one shown that never
//! showed itself was discarded. A present nothing shows in time is estimated: shown
//! as many refreshes after the first vblank following its GPU work as the last presents shown
//! exactly were (one where none were: DWM composes it on that vblank and shows it on the next).
//! DWM goes on taking the presents of a window that others cover and may even time them, but shows
//! none, so all of those are estimated.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, OnceLock, mpsc};

use gpui::present_feedback::{
    EstimateReason, PresentOutcome, PresentTiming, feedback_after_composition, next_present,
    present_feedback_wanted, present_queued, present_resolved, presents_ended, presents_refreshed,
    presents_slept, reporting,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, Owned};

use crate::composed_frames::{Composed, PrimaryFrames, WindowDisplay, newest_frame};
use crate::occlusion::Sight;

/// Refreshes a present may wait for statistics before the swap chain is taken to have none.
const PROBE_REFRESHES: i64 = 8;
/// Refreshes past its estimated one a present waits for a DWM frame that may hold it.
const FRAME_REFRESHES: i64 = 2;
const KEPT_VBLANKS: usize = 16;
const KEPT_DELAYS: usize = 8;
/// DWM decides what a frame holds around the time it says the frame started. Presents ready this
/// long before were seen to make it, in parts of a second.
const LATCH_MARGIN: i64 = 2_000;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pending {
    present: u64,
    count: u32,
    queued: i64,
    fence: u64,
    /// When its GPU work was known done; a lower bound, from the poll before the one that saw it.
    ready: Option<i64>,
    /// When its GPU work was seen done: an upper bound.
    done: Option<i64>,
    /// DWM's newest frame when it was queued.
    since: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stats {
    present_count: u32,
    present_refresh: u32,
    sync_refresh: u32,
    sync_qpc: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct Poll {
    now: i64,
    period: i64,
    vblank: i64,
    stats: Option<Stats>,
    /// DWM's frames for the window's display, where Windows tells.
    composed: Option<Vec<Composed>>,
    primary: PrimaryFrames,
    /// [`LATCH_MARGIN`] in ticks.
    margin: i64,
    /// The window can be seen.
    seen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Displayed {
        at: i64,
        refresh: i64,
        timing: PresentTiming,
    },
    Discarded,
}

#[derive(Default, PartialEq, Eq, Debug)]
enum Mode {
    #[default]
    Probing,
    Exact,
    Estimated,
}

#[derive(Default)]
pub(crate) struct Decoder {
    mode: Mode,
    /// The last present seen shown and its refresh.
    shown: Option<(u32, u32)>,
    /// Refreshes the statistics were sampled on, with their QPC times.
    vblanks: VecDeque<(u32, i64)>,
    /// The present on screen at the last refreshes the statistics were sampled on.
    on_screen: VecDeque<(i64, u32)>,
    last_poll: Option<i64>,
    /// For the last presents shown exactly, how many refreshes after the first vblank following
    /// their GPU work: 1 where DWM composes them, 0 where they flip straight to the display.
    delays: VecDeque<i64>,
    /// Whether the last statistics were of a present flipped without DWM.
    direct: bool,
    /// The start of the last DWM frame a present was shown with.
    credited: Option<i64>,
}

fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

fn offset(refresh: u32, from: u32) -> i64 {
    refresh.wrapping_sub(from) as i32 as i64
}

fn ceil_div(a: i64, b: i64) -> i64 {
    -(-a).div_euclid(b)
}

impl Decoder {
    pub(crate) fn decode(
        &mut self,
        pending: &mut VecDeque<Pending>,
        poll: Poll,
        done: impl Fn(u64) -> bool,
    ) -> Vec<(u64, Outcome)> {
        let mut out = Vec::new();
        let period = poll.period.max(1);
        for p in pending.iter_mut().filter(|p| p.ready.is_none()) {
            if done(p.fence) {
                p.ready = Some(p.queued.max(self.last_poll.unwrap_or(p.queued)));
                p.done = p.done.or(Some(poll.now));
            }
        }
        if !poll.seen {
            self.estimate(pending, &poll, 0, EstimateReason::NotVisible, &mut out);
            self.last_poll = Some(poll.now);
            return out;
        }
        let cutoff = poll.now - PROBE_REFRESHES * period;
        let overdue = pending.front().is_some_and(|p| p.queued < cutoff);
        let sampled = poll.stats.filter(|s| s.sync_qpc != 0);
        if let Some(s) = sampled {
            if self
                .vblanks
                .back()
                .is_none_or(|(r, _)| *r != s.sync_refresh)
            {
                // Once per sample: later the present it names is no longer pending.
                self.direct = flips_directly(&s, pending, &poll).unwrap_or(self.direct);
                self.vblanks.push_back((s.sync_refresh, s.sync_qpc));
                self.on_screen.push_back((s.sync_qpc, s.present_count));
                if self.vblanks.len() > KEPT_VBLANKS {
                    self.vblanks.pop_front();
                    self.on_screen.pop_front();
                }
            }
        }
        let mut theirs = false;
        let composed = poll.composed.as_ref().filter(|_| !self.direct);
        if let Some(frames) = composed {
            while let Some(outcome) = self.composed(pending, &poll, frames) {
                if let Some(front) = pending.pop_front() {
                    out.push((front.present, outcome));
                }
            }
            // Until then the present waits for a frame of DWM's to be shown.
            theirs = pending
                .front()
                .is_some_and(|p| frames.iter().any(|f| f.presented >= p.queued));
            if theirs && !overdue {
                self.last_poll = Some(poll.now);
                return out;
            }
        }
        match sampled.filter(|s| s.present_count != 0 && !theirs) {
            Some(stats) => {
                self.mode = Mode::Exact;
                self.exact(pending, stats, period, &mut out);
            }
            None if self.mode == Mode::Probing && overdue => self.mode = Mode::Estimated,
            None => {}
        }
        // Statistics can lag far behind (DWM updates a composed window's only now and then): a
        // present they have not shown a refresh after it would have been is estimated.
        let grace = if composed.is_some() {
            FRAME_REFRESHES * period
        } else if self.mode == Mode::Estimated {
            0
        } else {
            period
        };
        self.estimate(
            pending,
            &poll,
            grace,
            EstimateReason::NoStatistics,
            &mut out,
        );
        self.last_poll = Some(poll.now);
        out
    }

    /// What became of the oldest pending present by DWM's frames for its display; `None` while
    /// they do not tell yet.
    fn composed(
        &mut self,
        pending: &VecDeque<Pending>,
        poll: &Poll,
        frames: &[Composed],
    ) -> Option<Outcome> {
        let front = pending.front()?;
        let mut sure = true;
        let mut frames = frames
            .iter()
            .filter(|f| f.presented >= front.queued)
            .peekable();
        while let Some(frame) = frames.next() {
            let at = frame.shown?;
            let last = frames.peek().is_none();
            let on_screen = frame.synced.and_then(|synced| {
                self.on_screen
                    .iter()
                    .find(|(sync, _)| (sync - synced).abs() < poll.margin)
                    .map(|(_, count)| *count)
            });
            let (held, certain) = holds(front, frame, on_screen, last, poll)?;
            sure &= certain;
            // It may have been shown before, with a frame DWM noted nothing of.
            let by_unnoted = |p: &Pending| {
                let start = frame.unsure.map(|start| start + poll.margin);
                p.done.zip(start).is_some_and(|(done, start)| done <= start)
            };
            let earlier = held && by_unnoted(front);
            sure &= !earlier;
            // Two presents racing one frame were not both shown with it.
            if !held || (!certain && self.credited == Some(frame.start)) {
                continue;
            }
            // That frame took the newest present it could.
            let replaced = match earlier && !pending.get(1).is_some_and(by_unnoted) {
                true => Outcome::Displayed {
                    at: at - frame.refresh,
                    refresh: frame.refresh,
                    timing: PresentTiming::Estimated(EstimateReason::Undecided),
                },
                false => Outcome::Discarded,
            };
            if on_screen.is_some_and(|count| newer(count, front.count)) {
                return Some(replaced);
            }
            if let Some(next) = pending.get(1) {
                let (held, certain) = holds(next, frame, on_screen, last, poll)?;
                // Unless it is certain, the frame was for the older one and the next is for this.
                if held && certain {
                    return Some(replaced);
                }
                sure &= certain;
            }
            self.credited = Some(frame.start);
            return Some(Outcome::Displayed {
                at,
                refresh: frame.refresh,
                timing: match sure {
                    true => timing(frame.timed),
                    false => PresentTiming::Estimated(EstimateReason::Undecided),
                },
            });
        }
        None
    }

    /// The refreshes after the first vblank following its GPU work a present is estimated to show:
    /// the most common among the last shown exactly, the larger on a tie.
    fn delay(&self) -> i64 {
        (0..=2)
            .max_by_key(|d| self.delays.iter().filter(|x| *x == d).count())
            .filter(|_| !self.delays.is_empty())
            .unwrap_or(1)
    }

    fn time_of(&self, refresh: u32, anchor: (u32, i64), period: i64) -> (i64, bool) {
        match self.vblanks.iter().find(|(r, _)| *r == refresh) {
            Some(&(_, at)) => (at, true),
            None => (anchor.1 + offset(refresh, anchor.0) * period, false),
        }
    }

    fn exact(
        &mut self,
        pending: &mut VecDeque<Pending>,
        s: Stats,
        period: i64,
        out: &mut Vec<(u64, Outcome)>,
    ) {
        let anchor = (s.sync_refresh, s.sync_qpc);
        let upto = pending
            .iter()
            .take_while(|p| !newer(p.count, s.present_count))
            .count();
        if upto == 0 {
            return;
        }
        let floor = self.shown.map(|(_, r)| r);
        let resolved: Vec<Pending> = pending.drain(..upto).collect();
        let first = |p: &Pending| {
            let since = anchor.1 - p.ready.unwrap_or(p.queued).max(p.queued);
            anchor.0.wrapping_add((1 - ceil_div(since, period)) as u32)
        };
        if let Some(p) = resolved
            .last()
            .filter(|p| p.count == s.present_count && p.ready.is_some())
        {
            let delay = offset(s.present_refresh, first(p));
            if (0..=2).contains(&delay) {
                self.delays.push_back(delay);
                if self.delays.len() > KEPT_DELAYS {
                    self.delays.pop_front();
                }
            }
        }
        let delay = self.delay();
        // A present missed between two polls: shown, if at all, as long after the first vblank
        // following it as presents are, unless a later one took that refresh too.
        let slot = |p: &Pending| {
            let slot = first(p).wrapping_add(delay as u32);
            match floor {
                Some(floor) if !newer(slot, floor) => floor.wrapping_add(1),
                _ => slot,
            }
        };
        let refresh_of = |p: &Pending| {
            if p.count == s.present_count {
                s.present_refresh
            } else {
                slot(p)
            }
        };
        for (i, p) in resolved.iter().enumerate() {
            if p.count == s.present_count {
                let (at, exact) = self.time_of(s.present_refresh, anchor, period);
                out.push((
                    p.present,
                    self.displayed(s.present_refresh, at, exact, period),
                ));
                continue;
            }
            let mine = slot(p);
            let taken = resolved
                .get(i + 1)
                .is_some_and(|next| !newer(refresh_of(next), mine));
            if taken || !newer(s.present_refresh, mine) {
                out.push((p.present, Outcome::Discarded));
            } else {
                let (at, _) = self.time_of(mine, anchor, period);
                let timing = PresentTiming::Estimated(EstimateReason::NoStatistics);
                out.push((
                    p.present,
                    Outcome::Displayed {
                        at,
                        refresh: period,
                        timing,
                    },
                ));
            }
        }
        self.shown = Some((s.present_count, s.present_refresh));
    }

    fn displayed(&self, refresh: u32, at: i64, exact: bool, period: i64) -> Outcome {
        let before = self
            .vblanks
            .iter()
            .find(|(r, _)| *r == refresh.wrapping_sub(1));
        let interval = match before {
            Some(&(_, prev)) if exact => at - prev,
            _ => period,
        };
        Outcome::Displayed {
            at,
            refresh: interval,
            timing: timing(exact),
        }
    }

    fn estimate(
        &mut self,
        pending: &mut VecDeque<Pending>,
        poll: &Poll,
        grace: i64,
        reason: EstimateReason,
        out: &mut Vec<(u64, Outcome)>,
    ) {
        let period = poll.period.max(1);
        let delay = self.delay();
        let slot = |ready: i64| poll.vblank + ceil_div(ready + 1 - poll.vblank, period) * period;
        while let Some(front) = pending.front() {
            let Some(ready) = front.ready else { break };
            let mine = slot(ready);
            let at = mine + delay * period;
            if at + grace > poll.now {
                break;
            }
            let taken = pending
                .get(1)
                .is_some_and(|next| next.ready.is_some_and(|r| slot(r) == mine));
            let present = front.present;
            pending.pop_front();
            out.push((
                present,
                if taken {
                    Outcome::Discarded
                } else {
                    Outcome::Displayed {
                        at,
                        refresh: period,
                        timing: PresentTiming::Estimated(reason),
                    }
                },
            ));
        }
    }
}

fn timing(measured: bool) -> PresentTiming {
    match measured {
        true => PresentTiming::Exact,
        false => PresentTiming::Estimated(EstimateReason::NotedLate),
    }
}

/// Whether the present `s` names was flipped to the display without DWM, where that can be told.
fn flips_directly(s: &Stats, pending: &VecDeque<Pending>, poll: &Poll) -> Option<bool> {
    if s.sync_qpc < poll.primary.from {
        return None;
    }
    let frame = poll.primary.shown.iter().filter(|f| f.0 == s.sync_qpc);
    let Some(presented) = frame.map(|f| f.1).max() else {
        return Some(true);
    };
    match pending.iter().find(|p| p.count == s.present_count) {
        // DWM was done with the frame by then: both only reached the display together.
        Some(p) if p.queued > presented => Some(true),
        Some(p) => (p.done? <= presented + poll.margin).then_some(false),
        None => (s.present_refresh == s.sync_refresh).then_some(false),
    }
}

/// Whether `frame`, shown with the present `on_screen` if that is known, had taken `p` or one
/// after it, and whether that is certain. `last` when DWM has composed nothing for the display
/// since. `None` while waiting may still tell.
fn holds(
    p: &Pending,
    frame: &Composed,
    on_screen: Option<u32>,
    last: bool,
    poll: &Poll,
) -> Option<(bool, bool)> {
    let done = p.done.filter(|_| p.queued <= frame.presented);
    let in_time = done.is_some_and(|done| done + poll.margin <= frame.start);
    if let Some(count) = on_screen {
        let named = !newer(p.count, count);
        // The statistics can trail what DWM composes by a present: then neither is certain.
        return Some((named || in_time, named || !in_time));
    }
    let Some(done) = done else {
        return Some((false, true));
    };
    if in_time {
        return Some((true, true));
    }
    let settled = frame.shown.unwrap_or(frame.presented) + 2 * frame.refresh <= poll.now;
    if !settled && (last || frame.synced.is_some()) {
        return None;
    }
    // Had the frame missed the present, DWM would have composed another for it.
    if last {
        return Some((true, true));
    }
    // DWM composes for a display when something on it changed, most likely this window.
    Some((done <= frame.presented + poll.margin, false))
}

struct Chain {
    hwnd: isize,
    swap_chain: IDXGISwapChain,
    fence: Option<ID3D12Fence>,
    pending: VecDeque<Pending>,
    decoder: Decoder,
    display: WindowDisplay,
    sight: Sight,
}

// SAFETY: DXGI swap chains and D3D12 fences are free-threaded; the chain is only reached under
// `CHAINS`' lock.
unsafe impl Send for Chain {}

static CHAINS: Mutex<Vec<Chain>> = Mutex::new(Vec::new());

fn chains() -> std::sync::MutexGuard<'static, Vec<Chain>> {
    CHAINS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A present waits for its outcome, or an outcome for the next refresh to be handed out. Written
/// under [`CHAINS`].
static UNSETTLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn unsettled() -> bool {
    UNSETTLED.load(Ordering::Acquire) && present_feedback_wanted()
}

static FREQUENCY: LazyLock<i64> = LazyLock::new(|| {
    let mut f = 0;
    // SAFETY: always succeeds on XP and later.
    unsafe { QueryPerformanceFrequency(&mut f).ok() };
    f.max(1)
});

pub fn qpc() -> i64 {
    let mut now = 0;
    // SAFETY: always succeeds on XP and later.
    unsafe { QueryPerformanceCounter(&mut now).ok() };
    now
}

/// QPC ticks to nanoseconds, as mpv's `mp_raw_time_ns` converts them.
pub fn qpc_ns(ticks: i64) -> u64 {
    let f = *FREQUENCY;
    let ticks = ticks.max(0);
    ((ticks / f) * 1_000_000_000 + (ticks % f) * 1_000_000_000 / f) as u64
}

fn ticks_ns(ticks: i64) -> u64 {
    (ticks.max(0) as i128 * 1_000_000_000 / *FREQUENCY as i128) as u64
}

fn to_platform(outcome: Outcome) -> PresentOutcome {
    match outcome {
        Outcome::Displayed {
            at,
            refresh,
            timing,
        } => PresentOutcome::Displayed {
            at_ns: qpc_ns(at),
            refresh_ns: ticks_ns(refresh),
            timing,
        },
        Outcome::Discarded => PresentOutcome::Discarded,
    }
}

/// Now, and the compositor's next vblank and refresh period, in QPC ticks.
fn clock() -> (i64, i64, i64) {
    let mut timing = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a sized struct; a null window asks for the compositor's own timing.
    let (vblank, period) =
        match unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing) } {
            Ok(()) => (timing.qpcVBlank as i64, timing.qpcRefreshPeriod as i64),
            Err(_) => (0, 0),
        };
    let now = qpc();
    let period = if period > 0 { period } else { *FREQUENCY / 60 };
    (now, if vblank > 0 { vblank } else { now }, period)
}

/// Reads `chain`'s statistics and settles what they show.
fn sample(chain: &mut Chain, (now, vblank, period): (i64, i64, i64)) -> Vec<(u64, Outcome)> {
    if chain.pending.is_empty() {
        return Vec::new();
    }
    let mut raw = DXGI_FRAME_STATISTICS::default();
    // SAFETY: a live swap chain; statistics are read-only.
    let stats = unsafe { chain.swap_chain.GetFrameStatistics(&mut raw) }
        .ok()
        .map(|()| Stats {
            present_count: raw.PresentCount,
            present_refresh: raw.PresentRefreshCount,
            sync_refresh: raw.SyncRefreshCount,
            sync_qpc: raw.SyncQPCTime,
        });
    let fence = chain.fence.clone();
    let done = |value: u64| {
        fence
            .as_ref()
            // SAFETY: a live fence.
            .is_none_or(|f| unsafe { f.GetCompletedValue() } >= value)
    };
    // After the statistics: a present they name was in a frame DWM had confirmed by then.
    chain.display.follow(HWND(chain.hwnd as _), now, *FREQUENCY);
    let since = chain.pending.front().map_or(0, |p| p.since);
    let frames = chain.display.frames(since);
    let (vblank, period) = frames
        .as_ref()
        .and_then(|f| f.clock)
        .unwrap_or((vblank, period));
    let (composed, primary) = frames.map(|f| (f.composed, f.primary)).unzip();
    let poll = Poll {
        now,
        period,
        vblank,
        stats,
        composed,
        primary: primary.unwrap_or_default(),
        margin: *FREQUENCY / LATCH_MARGIN,
        seen: chain.sight.seen(chain.hwnd),
    };
    chain.decoder.decode(&mut chain.pending, poll, done)
}

/// Before a `Present`: when it began, and DWM's newest frame then.
pub(crate) fn presenting() -> (i64, u64) {
    if present_feedback_wanted() {
        (qpc(), newest_frame())
    } else {
        (0, 0)
    }
}

/// Whether the system slept since this was last asked: the clock of the presents ran on, and the
/// interrupt time did not.
fn slept() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    }
    const LEAST_MS: i64 = 100;
    static BEHIND_MS: AtomicI64 = AtomicI64::new(i64::MAX);
    let mut awake = 0;
    // SAFETY: writes the one value it is given.
    if unsafe { QueryUnbiasedInterruptTime(&mut awake) } == 0 {
        return false;
    }
    let behind = (qpc_ns(qpc()) / 1_000_000) as i64 - (awake / 10_000) as i64;
    behind.saturating_sub(BEHIND_MS.swap(behind, Ordering::AcqRel)) >= LEAST_MS
}

struct GpuWork {
    hwnd: isize,
    present: u64,
    fence: ID3D12Fence,
    value: u64,
}

/// Has a thread note when the GPU finishes `work`: a poll sees only that it did since the last.
fn note_when_done(work: GpuWork) {
    static WORK: OnceLock<Option<mpsc::Sender<GpuWork>>> = OnceLock::new();
    let sender = WORK.get_or_init(|| {
        let (sender, work) = mpsc::channel::<GpuWork>();
        std::thread::Builder::new()
            .name("PresentFences".to_owned())
            .spawn(move || {
                // SAFETY: an unnamed auto-reset event, owned by this thread.
                let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
                    return;
                };
                // SAFETY: the handle was just made and is closed once, here.
                let event = unsafe { Owned::new(event) };
                for work in work {
                    // SAFETY: a live fence and event. A removed device signals its fences.
                    let done = unsafe {
                        work.fence.SetEventOnCompletion(work.value, *event).is_ok()
                            && WaitForSingleObject(*event, 1_000).0 == 0
                    };
                    if done {
                        gpu_done(work.hwnd, work.present, qpc());
                    }
                }
            })
            .is_ok()
            .then_some(sender)
    });
    if let Some(sender) = sender {
        let _ = sender.send(work);
    }
}

fn gpu_done(hwnd: isize, present: u64, at: i64) {
    let mut chains = chains();
    let pending = chains
        .iter_mut()
        .filter(|c| c.hwnd == hwnd)
        .flat_map(|c| c.pending.iter_mut())
        .find(|p| p.present == present);
    if let Some(p) = pending {
        p.done = Some(p.done.map_or(at, |done| done.min(at)));
        p.ready = p.ready.or(Some(at));
    }
}

/// After a successful `Present` of `hwnd`'s swap chain, whose GPU work signals `fence`. The
/// statistics are read here too: a present shown before this one was queued is then seen
/// exactly, even when the vsync thread missed its refresh.
pub(crate) fn presented(
    hwnd: HWND,
    swap_chain: &IDXGISwapChain,
    fence: Option<(&ID3D12Fence, u64)>,
    (began, since): (i64, u64),
) {
    if began == 0 || !present_feedback_wanted() {
        return;
    }
    // SAFETY: a live swap chain.
    let Ok(count) = (unsafe { swap_chain.GetLastPresentCount() }) else {
        return;
    };
    let key = hwnd.0 as isize;
    let reporting = reporting();
    let (present, settled) = {
        let mut chains = chains();
        let mut settled = Vec::new();
        let index = match chains.iter().position(|c| c.hwnd == key) {
            Some(i) if chains[i].swap_chain.as_raw() == swap_chain.as_raw() => i,
            found => {
                if let Some(i) = found {
                    let old = chains.swap_remove(i);
                    settled.extend(old.pending.iter().map(|p| (p.present, Outcome::Discarded)));
                }
                chains.push(Chain {
                    hwnd: key,
                    swap_chain: swap_chain.clone(),
                    fence: None,
                    pending: VecDeque::new(),
                    decoder: Decoder::default(),
                    display: WindowDisplay::default(),
                    sight: Sight::default(),
                });
                chains.len() - 1
            }
        };
        let chain = &mut chains[index];
        settled.extend(sample(chain, clock()));
        chain.fence = fence.map(|(f, _)| f.clone());
        (next_present(), settled)
    };
    if slept() {
        presents_slept();
    }
    for (old, outcome) in settled {
        present_resolved(key as u64, old, to_platform(outcome));
    }
    present_queued(key as u64, present, qpc_ns(began));
    drop(reporting);
    let mut chains = chains();
    if let Some(chain) = chains.iter_mut().find(|c| c.hwnd == key) {
        chain.pending.push_back(Pending {
            present,
            count,
            queued: began,
            fence: fence.map_or(0, |(_, v)| v),
            ready: None,
            done: None,
            since,
        });
        UNSETTLED.store(true, Ordering::Release);
    }
    drop(chains);
    crate::frame_pacing::kick();
    if let Some((fence, value)) = fence {
        note_when_done(GpuWork {
            hwnd: key,
            present,
            fence: fence.clone(),
            value,
        });
    }
}

/// Before `hwnd`'s swap chain is released: an HWND can own only one flip-model swap chain, so
/// none may be kept alive here.
pub(crate) fn forget(hwnd: HWND) {
    let _reporting = reporting();
    let gone: Vec<u64> = {
        let mut chains = chains();
        let mut gone = Vec::new();
        chains.retain(|c| {
            let keep = c.hwnd != hwnd.0 as isize;
            if !keep {
                gone.extend(c.pending.iter().map(|p| p.present));
            }
            keep
        });
        UNSETTLED.fetch_or(!gone.is_empty(), Ordering::AcqRel);
        gone
    };
    for present in gone {
        present_resolved(hwnd.0 as u64, present, PresentOutcome::Discarded);
    }
    presents_ended(hwnd.0 as u64);
    crate::frame_pacing::kick();
}

static REFRESHED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// On the vsync thread, once per refresh, after the windows were asked to paint.
pub fn refreshed() {
    if !present_feedback_wanted() {
        return;
    }
    if !feedback_after_composition() {
        poll();
        return;
    }
    static THREAD: OnceLock<bool> = OnceLock::new();
    let spawned = *THREAD.get_or_init(|| {
        std::thread::Builder::new()
            .name("PresentFeedback".to_owned())
            .spawn(poll_after_composition)
            .is_ok()
    });
    if !spawned {
        poll();
        return;
    }
    let (seen, wake) = &REFRESHED;
    *seen.lock().unwrap_or_else(|e| e.into_inner()) = true;
    wake.notify_one();
}

/// The vsync thread wakes some tens of microseconds after the vblank, before DWM has published
/// that refresh's statistics; `DwmFlush` returns once it has. A waiter in `DwmFlush` also makes
/// DWM compose each refresh after the presents made in it, at one refresh of latency.
fn poll_after_composition() {
    let (seen, wake) = &REFRESHED;
    loop {
        {
            let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
            while !*seen {
                seen = wake.wait(seen).unwrap_or_else(|e| e.into_inner());
            }
            *seen = false;
        }
        // SAFETY: takes no arguments. Without composition it fails or returns at once.
        let _ = unsafe { DwmFlush() };
        poll();
    }
}

/// Once per refresh: from [`refreshed`], or the feedback thread after composition.
pub fn poll() {
    if !present_feedback_wanted() {
        return;
    }
    let clock = clock();
    let mut outcomes = Vec::new();
    let reporting = reporting();
    {
        let mut chains = chains();
        for chain in chains.iter_mut() {
            let hwnd = chain.hwnd as u64;
            outcomes.extend(sample(chain, clock).into_iter().map(|(p, o)| (hwnd, p, o)));
        }
        let waiting = chains.iter().any(|c| !c.pending.is_empty());
        UNSETTLED.store(waiting, Ordering::Release);
    }
    if !outcomes.is_empty() && slept() {
        presents_slept();
    }
    for (hwnd, present, outcome) in outcomes {
        present_resolved(hwnd, present, to_platform(outcome));
    }
    drop(reporting);
    presents_refreshed();
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: i64 = 1000;

    fn pending(present: u64, count: u32, queued: i64) -> Pending {
        Pending {
            present,
            count,
            queued,
            fence: 0,
            ready: None,
            done: None,
            since: 0,
        }
    }

    /// Statistics sampled on refresh `sync` (at `sync * P`), the last shown present `count` on `on`.
    fn poll(sync: u32, count: u32, on: u32) -> Poll {
        Poll {
            now: sync as i64 * P + 10,
            period: P,
            vblank: sync as i64 * P,
            stats: Some(Stats {
                present_count: count,
                present_refresh: on,
                sync_refresh: sync,
                sync_qpc: sync as i64 * P,
            }),
            composed: None,
            primary: PrimaryFrames::default(),
            margin: 0,
            seen: true,
        }
    }

    fn known(exact: bool, otherwise: EstimateReason) -> PresentTiming {
        match exact {
            true => PresentTiming::Exact,
            false => PresentTiming::Estimated(otherwise),
        }
    }

    fn shown(at_refresh: i64, exact: bool) -> Outcome {
        Outcome::Displayed {
            at: at_refresh * P,
            refresh: P,
            timing: known(exact, EstimateReason::NoStatistics),
        }
    }

    fn late(at: i64) -> Outcome {
        Outcome::Displayed {
            at,
            refresh: P,
            timing: PresentTiming::Estimated(EstimateReason::NotedLate),
        }
    }

    #[test]
    fn each_present_resolves_once_on_the_refresh_it_was_first_shown() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([pending(1, 10, 99 * P + 500)]);
        assert!(
            d.decode(&mut q, poll(100, 9, 99), |_| true).is_empty(),
            "not shown yet"
        );
        q.push_back(pending(2, 11, 100 * P + 500));
        assert_eq!(
            d.decode(&mut q, poll(101, 10, 101), |_| true),
            [(1, shown(101, true))]
        );
        assert_eq!(
            d.decode(&mut q, poll(102, 11, 102), |_| true),
            [(2, shown(102, true))]
        );
        assert!(q.is_empty());
        assert!(d.decode(&mut q, poll(103, 11, 102), |_| true).is_empty());
    }

    #[test]
    fn a_covered_windows_presents_are_never_exact_and_keep_the_grid() {
        let mut d = Decoder::default();
        let covered = |sync: u32, count: u32| Poll {
            seen: false,
            ..poll(sync, count, sync)
        };
        for n in 0..4 {
            let mut q = VecDeque::from([pending(1, 1, (100 + 2 * n) * P + 100)]);
            let sync = 102 + 2 * n as u32;
            d.decode(&mut q, covered(sync - 1, 0), |_| true);
            let hidden = PresentTiming::Estimated(EstimateReason::NotVisible);
            assert_eq!(
                d.decode(&mut q, covered(sync, 1), |_| true),
                [(
                    1,
                    Outcome::Displayed {
                        at: i64::from(sync) * P,
                        refresh: P,
                        timing: hidden
                    }
                )]
            );
        }
    }

    #[test]
    fn a_present_superseded_before_its_refresh_is_discarded() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([pending(1, 1, 99 * P + 100)]);
        assert_eq!(
            d.decode(&mut q, poll(100, 1, 100), |_| true),
            [(1, shown(100, true))]
        );
        // Two presents within one refresh: DWM shows only the second.
        q.extend([pending(2, 2, 100 * P + 100), pending(3, 3, 100 * P + 600)]);
        assert_eq!(
            d.decode(&mut q, poll(102, 3, 102), |_| true),
            [(2, Outcome::Discarded), (3, shown(102, true))]
        );
    }

    #[test]
    fn a_missed_poll_still_places_a_present_that_had_a_refresh_of_its_own() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([pending(1, 1, 99 * P + 100)]);
        d.decode(&mut q, poll(100, 1, 100), |_| true);
        // Polls on 101..103 were missed; present 2 had refresh 102 to itself, 3 took 104.
        q.extend([pending(2, 2, 100 * P + 300), pending(3, 3, 102 * P + 300)]);
        let out = d.decode(&mut q, poll(104, 3, 104), |_| true);
        assert_eq!(out, [(2, shown(102, false)), (3, shown(104, true))]);
        // A present sampled late, after its own refresh, is placed from the refresh counts.
        q.push_back(pending(4, 4, 104 * P + 300));
        let out = d.decode(&mut q, poll(108, 4, 106), |_| true);
        assert_eq!(out, [(4, late(106 * P))]);
    }

    #[test]
    fn a_present_the_statistics_lag_behind_is_estimated_a_refresh_after_its_own() {
        let mut d = Decoder::default();
        // Composed by DWM on the first vblank after it, shown on the next.
        let mut q = VecDeque::from([pending(1, 1, 99 * P + 100)]);
        d.decode(&mut q, poll(101, 1, 101), |_| true);
        q.push_back(pending(2, 2, 101 * P + 300));
        let stale = |now: i64| Poll {
            now,
            vblank: now - now % P,
            ..poll(101, 1, 101)
        };
        assert!(d.decode(&mut q, stale(103 * P + 10), |_| true).is_empty());
        assert_eq!(
            d.decode(&mut q, stale(104 * P + 10), |_| true),
            [(2, shown(103, false))]
        );
    }

    #[test]
    fn presents_are_estimated_as_late_as_the_last_ones_shown_exactly() {
        let mut d = Decoder::default();
        // Flipped straight to the display: shown on the first vblank after their GPU work.
        let mut q = VecDeque::new();
        for k in 0..4u32 {
            let r = 100 + k;
            q.push_back(pending(
                u64::from(k) + 1,
                k + 1,
                (i64::from(r) - 1) * P + 500,
            ));
            assert_eq!(
                d.decode(&mut q, poll(r, k + 1, r), |_| true),
                [(u64::from(k) + 1, shown(i64::from(r), true))]
            );
        }
        q.push_back(pending(5, 5, 103 * P + 500));
        let stale = |now: i64| Poll {
            now,
            vblank: now - now % P,
            ..poll(103, 4, 103)
        };
        assert!(d.decode(&mut q, stale(104 * P + 10), |_| true).is_empty());
        assert_eq!(
            d.decode(&mut q, stale(105 * P + 10), |_| true),
            [(5, shown(104, false))]
        );
    }

    /// Four presents flipped straight to the display, then a fifth queued in refresh 103 that
    /// missed 104 and was shown on 105.
    fn flipped_then_one_late() -> (Decoder, VecDeque<Pending>) {
        let mut d = Decoder::default();
        let mut q = VecDeque::new();
        for k in 0..4u32 {
            let r = 100 + k;
            q.push_back(pending(
                u64::from(k) + 1,
                k + 1,
                (i64::from(r) - 1) * P + 500,
            ));
            d.decode(&mut q, poll(r, k + 1, r), |_| true);
        }
        q.push_back(pending(5, 5, 103 * P + 500));
        (d, q)
    }

    /// The statistics as read `after` ticks into refresh `now_on`, last updated on `sync`.
    fn read(now_on: i64, after: i64, sync: u32, count: u32, on: u32) -> Poll {
        Poll {
            now: now_on * P + after,
            vblank: now_on * P,
            ..poll(sync, count, on)
        }
    }

    #[test]
    fn read_after_composition_a_present_shown_a_refresh_late_is_exact() {
        let (mut d, mut q) = flipped_then_one_late();
        assert!(
            d.decode(&mut q, read(104, 300, 104, 4, 103), |_| true)
                .is_empty()
        );
        assert_eq!(
            d.decode(&mut q, read(105, 300, 105, 5, 105), |_| true),
            [(5, shown(105, true))]
        );
    }

    #[test]
    fn read_at_the_vblank_a_present_shown_a_refresh_late_is_estimated_on_the_one_it_missed() {
        let (mut d, mut q) = flipped_then_one_late();
        assert!(
            d.decode(&mut q, read(104, 10, 103, 4, 103), |_| true)
                .is_empty()
        );
        assert_eq!(
            d.decode(&mut q, read(105, 10, 104, 4, 103), |_| true),
            [(5, shown(104, false))]
        );
    }

    #[test]
    fn a_present_left_no_refresh_between_its_neighbours_was_discarded() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([pending(1, 1, 99 * P + 100)]);
        d.decode(&mut q, poll(100, 1, 100), |_| true);
        q.extend([pending(2, 2, 100 * P + 300), pending(3, 3, 100 * P + 400)]);
        let out = d.decode(&mut q, poll(103, 3, 101), |_| true);
        assert_eq!(out, [(2, Outcome::Discarded), (3, late(101 * P))]);
    }

    #[test]
    fn a_present_made_while_untracked_still_anchors_the_ones_before_it() {
        let mut d = Decoder::default();
        // Present count 2 was not recorded; 1 had refresh 101 before it.
        let mut q = VecDeque::from([pending(1, 1, 99 * P + 100)]);
        assert_eq!(
            d.decode(&mut q, poll(103, 2, 102), |_| true),
            [(1, shown(101, false))]
        );
    }

    #[test]
    fn without_statistics_presents_are_estimated_and_superseded_ones_discarded() {
        let mut d = Decoder::default();
        let empty = |now: i64| Poll {
            now,
            period: P,
            vblank: now - now % P,
            stats: None,
            composed: None,
            primary: PrimaryFrames::default(),
            margin: 0,
            seen: true,
        };
        let mut q = VecDeque::from([pending(1, 1, 100 * P + 100)]);
        assert!(d.decode(&mut q, empty(101 * P + 10), |_| false).is_empty());
        // Statistics never came: estimated from then on, once the GPU is done.
        assert!(d.decode(&mut q, empty(110 * P + 10), |_| false).is_empty());
        assert!(
            d.decode(&mut q, empty(111 * P + 10), |_| true).is_empty(),
            "the GPU finished after the last poll: composed on 111, shown on 112"
        );
        let out = d.decode(&mut q, empty(112 * P + 10), |_| true);
        assert_eq!(out, [(1, shown(112, false))]);
        q.extend([pending(2, 2, 112 * P + 100), pending(3, 3, 112 * P + 200)]);
        let out = d.decode(&mut q, empty(114 * P + 10), |_| true);
        assert_eq!(out, [(2, Outcome::Discarded), (3, shown(114, false))]);
    }

    #[test]
    fn the_refresh_interval_is_measured_between_sampled_vblanks() {
        let mut d = Decoder::default();
        let at = |sync: u32, qpc: i64, count: u32| Poll {
            now: qpc + 10,
            period: P,
            vblank: qpc,
            stats: Some(Stats {
                present_count: count,
                present_refresh: sync,
                sync_refresh: sync,
                sync_qpc: qpc,
            }),
            composed: None,
            primary: PrimaryFrames::default(),
            margin: 0,
            seen: true,
        };
        let mut q = VecDeque::from([pending(1, 1, 9_500)]);
        assert!(d.decode(&mut q, at(10, 10_000, 0), |_| true).is_empty());
        let out = d.decode(&mut q, at(11, 11_700, 1), |_| true);
        assert_eq!(
            out,
            [(
                1,
                Outcome::Displayed {
                    at: 11_700,
                    refresh: 1_700,
                    timing: PresentTiming::Exact
                }
            )]
        );
    }

    /// A present queued at `queued` whose GPU work ended at `done`.
    fn finished(present: u64, queued: i64, done: i64) -> Pending {
        Pending {
            ready: Some(done),
            done: Some(done),
            ..pending(present, present as u32, queued)
        }
    }

    /// A DWM frame that takes 100 ticks to compose.
    fn frame(start: i64, shown: Option<i64>) -> Composed {
        Composed {
            start,
            presented: start + 100,
            shown,
            timed: true,
            refresh: P,
            synced: None,
            unsure: None,
        }
    }

    fn by_frames(now: i64, composed: &[Composed]) -> Poll {
        Poll {
            now,
            period: P,
            vblank: now - now % P,
            stats: None,
            composed: Some(composed.to_vec()),
            primary: PrimaryFrames::default(),
            margin: 50,
            seen: true,
        }
    }

    fn at(at: i64, exact: bool) -> Outcome {
        Outcome::Displayed {
            at,
            refresh: P,
            timing: known(exact, EstimateReason::Undecided),
        }
    }

    #[test]
    fn dwms_frames_time_a_present_on_the_windows_own_display() {
        let mut d = Decoder::default();
        // Statistics that name the present on another display's refreshes.
        let theirs = Poll {
            composed: Some(vec![frame(10_100, Some(11_300))]),
            ..poll(11, 1, 11)
        };
        let mut q = VecDeque::from([finished(1, 9_500, 9_700)]);
        assert_eq!(d.decode(&mut q, theirs, |_| true), [(1, at(11_300, true))]);
        // Not shown yet: it waits, and a poll that comes late loses nothing.
        q.push_back(finished(2, 11_500, 11_600));
        let frames = [frame(12_100, None)];
        assert!(
            d.decode(&mut q, by_frames(12_900, &frames), |_| true)
                .is_empty()
        );
        q.push_back(finished(3, 13_500, 13_600));
        let frames = [frame(12_100, Some(13_300)), frame(14_100, Some(15_300))];
        assert_eq!(
            d.decode(&mut q, by_frames(18_000, &frames), |_| true),
            [(2, at(13_300, true)), (3, at(15_300, true))]
        );
    }

    #[test]
    fn of_two_presents_one_frame_takes_the_later_is_shown() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_100, 9_200), finished(2, 9_500, 9_600)]);
        assert_eq!(
            d.decode(
                &mut q,
                by_frames(11_400, &[frame(10_100, Some(11_300))]),
                |_| true
            ),
            [(1, Outcome::Discarded), (2, at(11_300, true))]
        );
    }

    #[test]
    fn a_frame_whose_vblank_was_not_measured_is_estimated() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_500, 9_600), finished(2, 10_500, 10_600)]);
        let first = Composed {
            timed: false,
            ..frame(10_100, Some(11_300))
        };
        let frames = [first, frame(11_100, Some(12_300))];
        assert_eq!(
            d.decode(&mut q, by_frames(12_400, &frames), |_| true),
            [(1, late(11_300)), (2, at(12_300, true))]
        );
    }

    #[test]
    fn a_present_an_unnoted_frame_may_have_shown_is_neither_exact_nor_discarded() {
        let unsure = |start| Composed {
            unsure: Some(start),
            ..frame(12_100, Some(13_300))
        };
        // Ready before the frame nothing is known of started.
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_500, 9_600)]);
        assert_eq!(
            d.decode(&mut q, by_frames(13_400, &[unsure(11_100)]), |_| true),
            [(1, at(13_300, false))]
        );
        // The next one came after that frame, so this one had it to itself if it was shown at all.
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_500, 9_600), finished(2, 11_300, 11_500)]);
        assert_eq!(
            d.decode(&mut q, by_frames(13_400, &[unsure(10_100)]), |_| true),
            [(1, at(12_300, false)), (2, at(13_300, true))]
        );
        // Two that it may have shown, and only one refresh to show them on.
        let mut d = Decoder::default();
        let mut q = VecDeque::from([
            finished(1, 9_100, 9_200),
            finished(2, 9_500, 9_600),
            finished(3, 11_300, 11_500),
        ]);
        assert_eq!(
            d.decode(&mut q, by_frames(13_400, &[unsure(10_100)]), |_| true),
            [
                (1, Outcome::Discarded),
                (2, at(12_300, false)),
                (3, at(13_300, true))
            ]
        );
    }

    #[test]
    fn a_present_ready_as_a_frame_starts_is_exact_only_once_something_tells() {
        let race = || VecDeque::from([finished(1, 10_000, 10_120)]);
        let first = frame(10_100, Some(11_300));
        let second = frame(11_100, Some(12_300));

        // Nothing was composed after the frame, so it held the present.
        let (mut d, mut q) = (Decoder::default(), race());
        assert!(
            d.decode(&mut q, by_frames(11_400, &[first]), |_| true)
                .is_empty()
        );
        assert_eq!(
            d.decode(&mut q, by_frames(13_400, &[first]), |_| true),
            [(1, at(11_300, true))]
        );

        // Either frame may have.
        let (mut d, mut q) = (Decoder::default(), race());
        assert_eq!(
            d.decode(&mut q, by_frames(12_400, &[first, second]), |_| true),
            [(1, at(11_300, false))]
        );

        // The statistics say which present the first held, on the primary display's refresh.
        let first = Composed {
            synced: Some(10_900),
            ..first
        };
        let named = |count: u32| Poll {
            stats: Some(Stats {
                present_count: count,
                present_refresh: 11,
                sync_refresh: 11,
                sync_qpc: 10_900,
            }),
            ..by_frames(12_400, &[first, second])
        };
        for (count, shown) in [(1, 11_300), (0, 12_300)] {
            let (mut d, mut q) = (Decoder::default(), race());
            assert_eq!(
                d.decode(&mut q, named(count), |_| true),
                [(1, at(shown, true))]
            );
        }
    }

    #[test]
    fn statistics_that_do_not_fit_a_frame_make_it_estimated() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(5, 9_500, 9_600)]);
        let frame = Composed {
            synced: Some(12_900),
            ..frame(10_100, Some(11_300))
        };
        // They name a present that one was ready to replace.
        let poll = Poll {
            stats: Some(Stats {
                present_count: 4,
                present_refresh: 13,
                sync_refresh: 13,
                sync_qpc: 12_900,
            }),
            ..by_frames(13_400, &[frame])
        };
        assert_eq!(d.decode(&mut q, poll, |_| true), [(5, at(11_300, false))]);
    }

    #[test]
    fn presents_racing_every_frame_are_estimated_a_frame_each() {
        let mut d = Decoder::default();
        let mut q: VecDeque<_> = (0..4)
            .map(|n| finished(n + 1, 10_000 + n as i64 * P, 10_050 + n as i64 * P))
            .collect();
        let frames: Vec<_> = (0..5)
            .map(|n| frame(10_000 + n * P, Some(11_300 + n * P)))
            .collect();
        let out = d.decode(&mut q, by_frames(18_000, &frames), |_| true);
        assert_eq!(
            out,
            [1, 2, 3, 4].map(|n| (n, at(10_300 + n as i64 * P, false)))
        );
    }

    #[test]
    fn two_presents_racing_one_frame_do_not_share_its_vblank() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_900, 10_070), finished(2, 10_000, 10_120)]);
        let frames = [frame(10_100, Some(11_300)), frame(11_100, Some(12_300))];
        assert_eq!(
            d.decode(&mut q, by_frames(15_000, &frames), |_| true),
            [(1, at(11_300, false)), (2, at(12_300, false))]
        );
    }

    #[test]
    fn statistics_stamped_with_a_frame_that_could_hold_the_present_are_dwms() {
        let read = |shown: &[(i64, i64)]| Poll {
            primary: PrimaryFrames {
                from: 5_000,
                shown: shown.to_vec(),
            },
            margin: 50,
            seen: true,
            ..poll(12, 1, 12)
        };
        let q = VecDeque::from([finished(1, 9_500, 9_700)]);
        let direct = |poll: Poll| flips_directly(&poll.stats.unwrap(), &q, &poll);
        assert_eq!(direct(read(&[(12_000, 10_100)])), Some(false));
        assert_eq!(direct(read(&[(12_000, 9_400)])), Some(true));
        assert_eq!(direct(read(&[(12_000, 9_600)])), None);
        assert_eq!(direct(read(&[(11_000, 9_100)])), Some(true));
        // From before the frames looked at.
        let mut early = read(&[]);
        early.primary.from = 12_500;
        assert_eq!(direct(early), None);
    }

    /// DWM composes for other windows on every refresh while this one flips on a plane of its own.
    #[test]
    fn dwms_frames_do_not_time_a_window_that_flips_without_it() {
        for every in [1, 3] {
            let mut d = Decoder::default();
            let mut q = VecDeque::new();
            let mut out = Vec::new();
            for refresh in 10..40_u32 {
                let count = (refresh - 10) / every + 1;
                let on = 10 + (count - 1) * every;
                let vblank = refresh as i64 * P;
                if on == refresh {
                    q.push_back(finished(count as u64, vblank - 700, vblank - 600));
                }
                let mut read = poll(refresh, count, on);
                read.margin = 50;
                let starts = (vblank - 8 * P..=vblank).step_by(P as usize);
                let shown = |start: i64| (start + 2 * P <= vblank).then_some(start + 2 * P);
                read.composed = Some(starts.clone().map(|s| frame(s, shown(s))).collect());
                read.primary = PrimaryFrames {
                    from: 0,
                    shown: starts.filter_map(|s| Some((shown(s)?, s + 100))).collect(),
                };
                out.extend(d.decode(&mut q, read.clone(), |_| true));
                assert!(d.decode(&mut q, read, |_| true).is_empty());
                assert!(d.direct);
            }
            let expected: Vec<_> = (0..30 / every)
                .map(|n| ((n + 1) as u64, shown((10 + n * every) as i64, true)))
                .collect();
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn a_present_dwm_composes_no_frame_for_is_the_swap_chains_to_tell() {
        let mut d = Decoder::default();
        let mut q = VecDeque::from([finished(1, 9_500, 9_700)]);
        let flipped = |sync: u32, count: u32| Poll {
            composed: Some(vec![frame(8_100, Some(9_300))]),
            ..poll(sync, count, sync)
        };
        assert_eq!(
            d.decode(&mut q, flipped(10, 1), |_| true),
            [(1, shown(10, true))]
        );
        // Nor does the swap chain: estimated in the end.
        q.push_back(finished(2, 10_500, 10_700));
        assert!(d.decode(&mut q, flipped(12, 1), |_| true).is_empty());
        let out = d.decode(&mut q, flipped(14, 1), |_| true);
        assert!(matches!(
            out[..],
            [(
                2,
                Outcome::Displayed {
                    timing: PresentTiming::Estimated(_),
                    ..
                }
            )]
        ));
    }
}
