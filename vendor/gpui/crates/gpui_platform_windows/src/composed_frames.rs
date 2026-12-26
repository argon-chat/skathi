//! vue-native fork: the frames DWM composed for one display, and when each reached it, from
//! DirectComposition's frame statistics (Windows 11).
//!
//! DWM starts its frames on the primary display's vblanks, whichever display they are for, and
//! stamps every swap chain's statistics with that display's refreshes. Only these statistics are
//! kept per display.

use std::sync::OnceLock;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, LUID, POINT};
use windows::Win32::Graphics::DirectComposition::{
    COMPOSITION_FRAME_ID_CONFIRMED, COMPOSITION_FRAME_ID_CREATED, COMPOSITION_FRAME_ID_TYPE,
    COMPOSITION_FRAME_STATS, COMPOSITION_TARGET_ID, COMPOSITION_TARGET_STATS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{HRESULT, s, w};

/// Frames looked back over at most; Windows keeps 300.
const LOOKBACK: u64 = 64;
/// Frames before the ones asked for, that a completion then may be of.
const EARLIER: u64 = 8;
/// Refreshes a frame takes to its completion at most.
const COMPLETION: i64 = 4;
/// Displays a frame may be for.
const TARGETS: usize = 16;

type GetFrameId = unsafe extern "system" fn(COMPOSITION_FRAME_ID_TYPE, *mut u64) -> HRESULT;
type GetStatistics = unsafe extern "system" fn(
    u64,
    *mut COMPOSITION_FRAME_STATS,
    u32,
    *mut COMPOSITION_TARGET_ID,
    *mut u32,
) -> HRESULT;
type GetTargetStatistics = unsafe extern "system" fn(
    u64,
    *const COMPOSITION_TARGET_ID,
    *mut COMPOSITION_TARGET_STATS,
) -> HRESULT;

struct Api {
    frame_id: GetFrameId,
    statistics: GetStatistics,
    target_statistics: GetTargetStatistics,
}

/// Looked up rather than linked: Windows 10 does not have them.
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: a system DLL by name, and its exports under their documented signatures.
        unsafe {
            let dcomp = LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let frame_id = GetProcAddress(dcomp, s!("DCompositionGetFrameId"))?;
            let statistics = GetProcAddress(dcomp, s!("DCompositionGetStatistics"))?;
            let target_statistics = GetProcAddress(dcomp, s!("DCompositionGetTargetStatistics"))?;
            Some(Api {
                frame_id: std::mem::transmute::<_, GetFrameId>(frame_id),
                statistics: std::mem::transmute::<_, GetStatistics>(statistics),
                target_statistics: std::mem::transmute::<_, GetTargetStatistics>(target_statistics),
            })
        }
    })
    .as_ref()
}

/// A DWM frame that was presented to the display. Times are in QPC ticks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Composed {
    /// When DWM started composing it: it holds what was ready by then.
    pub(crate) start: i64,
    /// When DWM handed it to the display.
    pub(crate) presented: i64,
    /// The vblank it was shown on, once it was.
    pub(crate) shown: Option<i64>,
    /// `shown` is measured, not the vblank DWM composed it for.
    pub(crate) timed: bool,
    /// The display's refresh period.
    pub(crate) refresh: i64,
    /// Where DWM composed the frame for the primary display too, the vblank it was shown on
    /// there (0 until it was): the refresh a swap chain's statistics put the frame's presents on.
    /// `None` too where that refresh may stand for more than one frame.
    pub(crate) synced: Option<i64>,
    /// DWM showed something on the display since the frame before this one, in a frame it noted
    /// nothing of that started at this time at the latest.
    pub(crate) unsure: Option<i64>,
}

/// What DWM did for a display lately.
#[derive(Debug, Default)]
pub(crate) struct DisplayFrames {
    /// Oldest first.
    pub(crate) composed: Vec<Composed>,
    /// A vblank of the display and its refresh period.
    pub(crate) clock: Option<(i64, i64)>,
    pub(crate) primary: PrimaryFrames,
}

/// When DWM's frames completed on the primary display, as swap chains' statistics are stamped.
#[derive(Clone, Debug)]
pub(crate) struct PrimaryFrames {
    /// Completions from here on are all in `shown`; `i64::MAX` while the display is not known.
    pub(crate) from: i64,
    /// The completion, and when DWM had presented the frame.
    pub(crate) shown: Vec<(i64, i64)>,
}

impl Default for PrimaryFrames {
    fn default() -> Self {
        Self {
            from: i64::MAX,
            shown: Vec::new(),
        }
    }
}

/// The newest DWM frame's ID, to read [`WindowDisplay::frames`] from; 0 where there are none.
pub(crate) fn newest_frame() -> u64 {
    api().map_or(0, |api| frame_id(api, COMPOSITION_FRAME_ID_CREATED))
}

fn frame_id(api: &Api, kind: COMPOSITION_FRAME_ID_TYPE) -> u64 {
    let mut id = 0;
    // SAFETY: writes the one value it is given.
    let read = unsafe { (api.frame_id)(kind, &mut id) };
    if read.is_ok() { id } else { 0 }
}

/// A display as DWM's statistics name it.
#[derive(Default)]
struct Display {
    monitor: HMONITOR,
    source: Option<(LUID, u32)>,
    looked_up: i64,
    /// DWM's frames were for other displays only: idle, or no longer named by `source`.
    absent: bool,
}

impl Display {
    /// Whether to look the display up at `now`: a new one, or one that was not found at most
    /// once in `again`.
    fn due(&self, monitor: HMONITOR, now: i64, again: i64) -> bool {
        monitor != self.monitor
            || (self.source.is_none() || self.absent) && now - self.looked_up >= again
    }

    fn set(&mut self, monitor: HMONITOR, now: i64, again: i64) {
        if !self.due(monitor, now, again) {
            return;
        }
        self.monitor = monitor;
        self.looked_up = now;
        self.absent = false;
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: a sized struct.
        self.source = unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }
            .as_bool()
            .then(|| source_of(&info.szDevice))
            .flatten();
    }

    /// What DWM did for the display in the frame `id`, which was for `targets`.
    fn stats(
        &self,
        api: &Api,
        id: u64,
        targets: &[COMPOSITION_TARGET_ID],
    ) -> Option<COMPOSITION_TARGET_STATS> {
        let (adapter, source) = self.source?;
        let target = targets
            .iter()
            .find(|t| t.displayAdapterLuid == adapter && t.vidPnSourceId == source)?;
        let mut stats = COMPOSITION_TARGET_STATS::default();
        // SAFETY: a target of this frame, and a sized struct.
        unsafe { (api.target_statistics)(id, target, &mut stats) }
            .is_ok()
            .then_some(stats)
    }
}

/// When a frame was shown, and whether that was measured. DWM notes the last completed present of
/// the display when it next looks, which can be a later one than the frame's own: then the frame
/// was shown before that, from the vblank it was composed for (`target`) on.
fn shown(stats: &COMPOSITION_TARGET_STATS, target: i64) -> Option<(i64, bool)> {
    let at = stats.completedStats.time as i64;
    if at == 0 {
        return None;
    }
    if stats.completedStats.presentCount == stats.presentedStats.presentCount {
        return Some((at, true));
    }
    let refresh = (stats.vblankDuration as i64).max(1);
    let refreshes = (at - target + refresh / 8) / refresh;
    Some((at - refreshes.max(1) * refresh, false))
}

/// Frames DWM noted no present of, since the last one it did: each its start and `synced`.
#[derive(Default)]
struct Unnoted {
    frames: Vec<(i64, Option<i64>)>,
    /// The display's present and refresh counts at the last frame noted.
    before: Option<(u32, u32)>,
}

impl Unnoted {
    fn add(&mut self, start: i64, synced: Option<i64>, own: &COMPOSITION_TARGET_STATS) {
        let last = &own.presentedStats;
        self.before
            .get_or_insert((last.presentCount, last.refreshCount));
        self.frames.push((start, synced));
    }

    /// The frames as shown, by the next one noted (`next`, presented as `stats` says). On a display
    /// out of step with the primary one DWM can present a frame once its record is closed. The
    /// display's counts then skip exactly its present and its refresh. Where they skip something
    /// else, `next` says so; where nothing, the frames were for a display on which nothing changed.
    fn settle(&mut self, next: &mut Composed, stats: &COMPOSITION_TARGET_STATS) -> Vec<Composed> {
        let frames = std::mem::take(&mut self.frames);
        let last = &stats.presentedStats;
        let counts = (last.presentCount, last.refreshCount);
        let Some(before) = self.before.replace(counts) else {
            return Vec::new();
        };
        let presents = counts.0.wrapping_sub(before.0);
        let refreshes = counts.1.wrapping_sub(before.1);
        let ahead = frames.len();
        if presents <= 1 {
            return Vec::new();
        }
        if presents as usize != ahead + 1 || refreshes != presents {
            let latest = frames.last().map(|f| f.0);
            next.unsure = Some(latest.unwrap_or(next.start - next.refresh));
            return Vec::new();
        }
        let due = last.time as i64;
        // Late itself, it was taken for shown on a refresh the counts are not of.
        let on_time = next
            .shown
            .is_some_and(|at| (at - due).abs() < next.refresh / 2);
        let composed = |(i, (start, synced))| Composed {
            start,
            presented: start + (next.presented - next.start),
            shown: next.shown.map(|_| due - (ahead - i) as i64 * next.refresh),
            timed: next.timed && on_time,
            synced,
            ..*next
        };
        frames.into_iter().enumerate().map(composed).collect()
    }
}

/// The display a window is on, and the primary one.
#[derive(Default)]
pub(crate) struct WindowDisplay {
    own: Display,
    primary: Display,
}

impl WindowDisplay {
    /// Looks up where `hwnd` is `now`; a display it could not find again after `again` ticks.
    pub(crate) fn follow(&mut self, hwnd: HWND, now: i64, again: i64) {
        if api().is_none() {
            return;
        }
        // SAFETY: any window handle, live or not, and any point answer with a monitor.
        unsafe {
            let own = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            self.own.set(own, now, again);
            let primary = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            self.primary.set(primary, now, again);
        }
    }

    /// DWM's frames from `since` on; `None` where Windows does not tell.
    pub(crate) fn frames(&mut self, since: u64) -> Option<DisplayFrames> {
        let api = api()?;
        self.own.source?;
        let last = frame_id(api, COMPOSITION_FRAME_ID_CONFIRMED);
        let (mut any, mut found, mut found_primary) = (false, false, false);
        let mut frames = DisplayFrames::default();
        let mut last_synced = 0;
        let mut unnoted = Unnoted::default();
        let first = since.saturating_sub(EARLIER);
        for id in first.max(last.saturating_sub(LOOKBACK))..=last {
            let mut stats = COMPOSITION_FRAME_STATS::default();
            let mut targets = [COMPOSITION_TARGET_ID::default(); TARGETS];
            let mut count = 0;
            // SAFETY: a sized struct, and room for as many targets as it is told of.
            let read = unsafe {
                (api.statistics)(
                    id,
                    &mut stats,
                    TARGETS as u32,
                    targets.as_mut_ptr(),
                    &mut count,
                )
            };
            if read.is_err() {
                continue;
            }
            let targets = &targets[..TARGETS.min(count as usize)];
            any |= !targets.is_empty();
            let primary = self.primary.stats(api, id, targets);
            found_primary |= primary.is_some();
            let from = stats.startTime as i64 + COMPLETION * stats.framePeriod as i64;
            if self.primary.source.is_some() {
                frames.primary.from = frames.primary.from.min(from);
            }
            if let Some(p) = primary.filter(|p| p.completedStats.time != 0) {
                let completed = (p.completedStats.time as i64, p.presentTime as i64);
                frames.primary.shown.push(completed);
            }
            let Some(own) = self.own.stats(api, id, targets) else {
                continue;
            };
            found = true;
            let refresh = own.vblankDuration as i64;
            if own.presentedStats.time != 0 && refresh > 0 {
                frames.clock = Some((own.presentedStats.time as i64, refresh));
            }
            let synced = primary.filter(|p| p.presentTime != 0).and_then(|p| {
                let raw = p.completedStats.time as i64;
                let alone = raw == 0
                    || raw != last_synced
                        && p.completedStats.presentCount == p.presentedStats.presentCount;
                last_synced = raw;
                alone.then_some(raw)
            });
            let start = stats.startTime as i64;
            if own.presentTime == 0 {
                unnoted.add(start, synced, &own);
                continue;
            }
            let shown_at = shown(&own, stats.targetTime as i64);
            let mut noted = Composed {
                start,
                presented: own.presentTime as i64,
                shown: shown_at.map(|(at, _)| at),
                timed: shown_at.is_some_and(|(_, timed)| timed),
                refresh: refresh.max(1),
                synced,
                unsure: None,
            };
            frames.composed.extend(unnoted.settle(&mut noted, &own));
            frames.composed.push(noted);
        }
        self.own.absent = any && !found;
        self.primary.absent = any && !found_primary;
        found.then_some(frames)
    }
}

fn active_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    // The displays can change between the two calls.
    for _ in 0..4 {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: writes the two counts.
        let sized =
            unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) };
        if sized != ERROR_SUCCESS {
            return None;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        // SAFETY: arrays as long as their counts say.
        let queried = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths,
                path.as_mut_ptr(),
                &mut modes,
                mode.as_mut_ptr(),
                None,
            )
        };
        if queried == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        path.truncate(paths as usize);
        return (queried == ERROR_SUCCESS).then_some(path);
    }
    None
}

/// The adapter and source that scan out the GDI display `name`.
fn source_of(name: &[u16; 32]) -> Option<(LUID, u32)> {
    active_paths()?.iter().find_map(|p| {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        source.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        source.header.adapterId = p.sourceInfo.adapterId;
        source.header.id = p.sourceInfo.id;
        // SAFETY: the header names the struct it starts and its size.
        let named = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) };
        (named == 0 && source.viewGdiDeviceName == *name)
            .then_some((p.sourceInfo.adapterId, p.sourceInfo.id))
    })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::DirectComposition::COMPOSITION_STATS;

    use super::*;

    #[test]
    fn a_display_not_found_is_looked_up_again_after_a_while() {
        let monitor = HMONITOR(1 as _);
        let known = |source, absent| Display {
            monitor,
            source,
            looked_up: 5_000,
            absent,
        };
        let source = Some((LUID::default(), 1));
        assert!(!known(source, false).due(monitor, 9_000, 1_000));
        assert!(known(source, false).due(HMONITOR(2 as _), 5_001, 1_000));
        for lost in [known(None, false), known(source, true)] {
            assert!(!lost.due(monitor, 5_999, 1_000));
            assert!(lost.due(monitor, 6_000, 1_000));
        }
    }

    fn counted(present: u32, refresh: u32, time: u64) -> COMPOSITION_TARGET_STATS {
        COMPOSITION_TARGET_STATS {
            presentedStats: COMPOSITION_STATS {
                presentCount: present,
                refreshCount: refresh,
                time,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// What a frame that started at 12 000 and was shown at `shown` settles after unnoted frames
    /// with these starts, and how it is `unsure`.
    fn settled(
        starts: &[i64],
        shown: i64,
        after: COMPOSITION_TARGET_STATS,
    ) -> (Vec<(i64, Option<i64>, bool)>, Option<i64>) {
        let mut next = Composed {
            start: 12_000,
            presented: 12_200,
            shown: Some(shown),
            timed: true,
            refresh: 1_000,
            synced: None,
            unsure: None,
        };
        let mut unnoted = Unnoted {
            before: Some((7, 90)),
            ..Default::default()
        };
        for start in starts {
            unnoted.add(*start, None, &counted(7, 90, 11_400));
        }
        let frames = unnoted.settle(&mut next, &after);
        let frames = frames.iter().map(|f| (f.start, f.shown, f.timed));
        (frames.collect(), next.unsure)
    }

    #[test]
    fn a_frame_presented_after_its_record_closed_is_shown_between_its_neighbours() {
        let (frames, unsure) = settled(&[11_000], 13_400, counted(9, 92, 13_400));
        assert_eq!(frames, [(11_000, Some(12_400), true)]);
        assert_eq!(unsure, None);
        // Nothing changed on the display while it was composed.
        let none = settled(&[11_000], 13_400, counted(8, 92, 13_400));
        assert_eq!(none, (Vec::new(), None));
    }

    #[test]
    fn a_frame_before_a_late_one_is_estimated_on_the_refresh_the_counts_give() {
        let (frames, _) = settled(&[11_000], 14_400, counted(9, 92, 13_400));
        assert_eq!(frames, [(11_000, Some(12_400), false)]);
    }

    #[test]
    fn a_frame_after_a_present_nothing_places_is_unsure() {
        // One of the two was presented, and nothing tells which.
        let two = settled(&[10_000, 11_000], 13_400, counted(9, 93, 13_400));
        assert_eq!(two, (Vec::new(), Some(11_000)));
        // DWM has no record at all of the frame between.
        let gone = settled(&[], 13_400, counted(9, 92, 13_400));
        assert_eq!(gone, (Vec::new(), Some(11_000)));
    }

    #[test]
    fn a_completion_of_a_later_present_leaves_the_frame_on_the_refresh_it_was_composed_for() {
        let stats = |completed: u32, at: u64| COMPOSITION_TARGET_STATS {
            vblankDuration: 1_000,
            presentedStats: COMPOSITION_STATS {
                presentCount: 7,
                ..Default::default()
            },
            completedStats: COMPOSITION_STATS {
                presentCount: completed,
                time: at,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(shown(&stats(6, 0), 10_000), None);
        // Its own, a refresh late.
        assert_eq!(shown(&stats(7, 11_000), 10_000), Some((11_000, true)));
        assert_eq!(shown(&stats(8, 13_010), 10_000), Some((10_010, false)));
        // On a display out of step with the target.
        assert_eq!(shown(&stats(8, 13_400), 10_000), Some((10_400, false)));
        // The later present was shown a refresh after it at the soonest.
        assert_eq!(shown(&stats(8, 10_400), 10_000), Some((9_400, false)));
    }
}
