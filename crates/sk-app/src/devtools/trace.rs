//! `trace`: a frame-by-frame record of where the host's time went during an interaction.
//!
//! A frame is the span between two `pump_frame` entries. The sk-tree phase counters are drained at
//! the NEXT frame's start, so a frame's record includes its own draw. Idle frames are not stored:
//! the next active frame carries their count (`idleBefore`).
//!
//! It shares `sk_tree::perf`'s counters with `SK_PERF`, so a trace refuses to start while `SK_PERF` is on.

use std::cell::{Cell, RefCell};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sk_tree::perf::{DomOp, FullReason, Phases, SyncCaller};

use sk_devtools_proto::trace as wire;

/// Active frames kept.
const DEFAULT_CAP: usize = 20_000;

#[derive(Clone)]
struct Frame {
    /// Since the trace started, at `pump_frame` entry.
    at_ms: f64,
    /// To the next frame's start.
    dur_ms: f32,
    /// `pump_frame` entry to `perf::pump_done`.
    pump_ms: f32,
    /// `rt.pump(...)` alone: timers, rAF, microtasks.
    js_ms: f32,
    /// `Shell::render` — our lowering of the tree into gpui elements.
    render_ms: f32,
    drew: bool,
    phases: Phases,
    /// gpui line-layout lookups, and the misses that shaped text.
    lookups: u64,
    shapes: u64,
    shape_ms: f32,
    /// Idle frames since the previous stored frame.
    idle_before: u32,
    marks: Vec<String>,
}

struct Trace {
    start: Instant,
    start_epoch_ms: f64,
    cap: usize,
    frames: Vec<Frame>,
    dropped: u64,
    /// The frame in progress.
    cur: Option<(Instant, Frame)>,
    /// When this frame's pump closed; `render` stamps land after it.
    pump_open: Option<Instant>,
    render_open: Option<Instant>,
    idle: u32,
    idle_ms: f64,
    lines: (u64, u64, u64),
    total_frames: u64,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
    static NATIVE_PROFILE_WINDOW: Cell<usize> = const { Cell::new(0) };
}

fn epoch_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn active() -> bool {
    TRACE.with(|t| t.borrow().is_some())
}

pub(crate) fn start(cap: Option<usize>) -> Result<wire::Trace, String> {
    if sk_tree::perf::env_enabled() {
        return Err(
            "SK_PERF is on and owns the phase counters (it drains them every second); \
                    a trace would read zeros. Restart the host without SK_PERF."
                .into(),
        );
    }
    sk_tree::perf::set_tracing(true);
    let _ = sk_tree::perf::take_all();
    let now = Instant::now();
    let at = epoch_ms();
    TRACE.with(|t| {
        *t.borrow_mut() = Some(Trace {
            start: now,
            start_epoch_ms: at,
            cap: cap.unwrap_or(DEFAULT_CAP).max(16),
            frames: Vec::new(),
            dropped: 0,
            cur: None,
            pump_open: None,
            render_open: None,
            idle: 0,
            idle_ms: 0.0,
            lines: gpui::line_layout_counters(),
            total_frames: 0,
        })
    });
    Ok(wire::Trace::Started(wire::Started {
        started: true,
        start_epoch_ms: at,
    }))
}

pub(crate) fn mark(label: &str) {
    sk_runtime::redjs::profiling::mark(label);
    TRACE.with(|t| {
        if let Some(tr) = t.borrow_mut().as_mut() {
            let at = tr.start.elapsed().as_secs_f64() * 1000.0;
            match tr.cur.as_mut() {
                Some((_, f)) => f.marks.push(label.to_string()),
                None => tr.frames.push(Frame::empty(at, vec![label.to_string()])),
            }
        }
    });
}

impl Frame {
    fn empty(at_ms: f64, marks: Vec<String>) -> Frame {
        Frame {
            at_ms,
            dur_ms: 0.0,
            pump_ms: 0.0,
            js_ms: 0.0,
            render_ms: 0.0,
            drew: false,
            phases: Phases::default(),
            lookups: 0,
            shapes: 0,
            shape_ms: 0.0,
            idle_before: 0,
            marks,
        }
    }

    fn idle(&self) -> bool {
        let p = &self.phases;
        self.marks.is_empty()
            && !self.drew
            && self.shapes == 0
            && p.restyle_passes == 0
            && p.build_passes == 0
            && p.draw_passes == 0
            && p.js_passes == 0
            && p.sync_layouts + p.sync_layout_refused == 0
            && p.observer_steps == 0
            && p.dom_ops.iter().all(|&n| n == 0)
            && p.layout_reads + p.style_reads + p.queries + p.scroll_reads == 0
            && self.pump_ms < 2.0
            && self.js_ms < 1.0
    }
}

pub(crate) fn frame_start() {
    sk_runtime::redjs::profiling::frame_start();
    if !active() {
        return;
    }
    let now = Instant::now();
    let phases = sk_tree::perf::take_all();
    let lines = gpui::line_layout_counters();
    TRACE.with(|t| {
        let mut t = t.borrow_mut();
        let Some(tr) = t.as_mut() else { return };
        if let Some((opened, mut f)) = tr.cur.take() {
            f.dur_ms = (now - opened).as_secs_f32() * 1000.0;
            // Replay runs in the pump but is reported as paint.
            f.pump_ms = (f.pump_ms - phases.replay_ms).max(0.);
            f.phases = phases;
            f.lookups = lines.0.saturating_sub(tr.lines.0);
            f.shapes = lines.1.saturating_sub(tr.lines.1);
            f.shape_ms = (lines.2.saturating_sub(tr.lines.2)) as f32 / 1e6;
            tr.total_frames += 1;
            if f.idle() {
                tr.idle += 1;
                tr.idle_ms += f64::from(f.dur_ms);
            } else {
                f.idle_before = std::mem::take(&mut tr.idle);
                if tr.frames.len() >= tr.cap {
                    tr.frames.remove(0);
                    tr.dropped += 1;
                }
                tr.frames.push(f);
            }
        }
        tr.lines = lines;
        let at = (now - tr.start).as_secs_f64() * 1000.0;
        tr.cur = Some((now, Frame::empty(at, Vec::new())));
        tr.pump_open = Some(now);
    });
}

pub(crate) fn pump_done() {
    with_cur(|tr, now| {
        if let (Some(open), Some((_, f))) = (tr.pump_open.take(), tr.cur.as_mut()) {
            f.pump_ms += (now - open).as_secs_f32() * 1000.0;
        }
    });
}

pub(crate) fn note_js(ms: f32) {
    with_cur(|tr, _| {
        if let Some((_, f)) = tr.cur.as_mut() {
            f.js_ms += ms;
        }
    });
}

pub(crate) fn render_begin() {
    with_cur(|tr, now| tr.render_open = Some(now));
}

pub(crate) fn render_done() {
    with_cur(|tr, now| {
        if let (Some(open), Some((_, f))) = (tr.render_open.take(), tr.cur.as_mut()) {
            f.render_ms += (now - open).as_secs_f32() * 1000.0;
            f.drew = true;
        }
    });
}

fn with_cur(f: impl FnOnce(&mut Trace, Instant)) {
    TRACE.with(|t| {
        if let Some(tr) = t.borrow_mut().as_mut() {
            f(tr, Instant::now());
        }
    });
}

pub(crate) fn report(stop: bool, frames: bool) -> Result<wire::Trace, String> {
    let taken = TRACE.with(|t| {
        let mut t = t.borrow_mut();
        if stop {
            t.take()
        } else {
            t.as_ref().map(|tr| Trace {
                start: tr.start,
                start_epoch_ms: tr.start_epoch_ms,
                cap: tr.cap,
                frames: tr.frames.clone(),
                dropped: tr.dropped,
                cur: None,
                pump_open: None,
                render_open: None,
                idle: tr.idle,
                idle_ms: tr.idle_ms,
                lines: tr.lines,
                total_frames: tr.total_frames,
            })
        }
    });
    if stop {
        sk_tree::perf::set_tracing(false);
        let _ = sk_tree::perf::take_all();
    }
    let Some(tr) = taken else {
        return Err("no trace is running — `trace start` first".into());
    };
    Ok(wire::Trace::Report(Box::new(wire::Report {
        start_epoch_ms: tr.start_epoch_ms,
        elapsed_ms: round1(tr.start.elapsed().as_secs_f64() * 1000.),
        frames_total: tr.total_frames as f64,
        frames_stored: tr.frames.len(),
        frames_idle: tr.total_frames as f64 - tr.frames.len() as f64,
        dropped: tr.dropped as f64,
        summary: summary(&tr.frames),
        frames: frames.then(|| tr.frames.iter().map(frame_json).collect()),
    })))
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn dom_total(p: &Phases) -> u32 {
    p.dom_ops.iter().sum()
}

fn dom_span_ms(p: &Phases) -> f32 {
    match (p.dom_first, p.dom_last) {
        (Some(a), Some(b)) => (b - a).as_secs_f32() * 1000.0,
        _ => 0.0,
    }
}

fn frame_json(f: &Frame) -> wire::Frame {
    let p = &f.phases;
    let mut o = wire::Frame {
        t: round1(f.at_ms),
        dur: r2(f.dur_ms),
        pump: r2(f.pump_ms),
        js: r2(f.js_ms),
        idle_before: (f.idle_before > 0).then_some(f.idle_before as f64),
        marks: f.marks.clone(),
        ..Default::default()
    };
    if p.js_passes > 0 {
        o.input_js = Some(wire::InputJs {
            n: f64::from(p.js_passes),
            ms: r2(p.js_ms),
        });
    }
    if dom_total(p) > 0 {
        let mut d: std::collections::BTreeMap<String, f64> = DomOp::NAMES
            .iter()
            .zip(p.dom_ops.iter())
            .filter(|(_, n)| **n > 0)
            .map(|(name, n)| (name.to_string(), f64::from(*n)))
            .collect();
        d.insert("total".into(), f64::from(dom_total(p)));
        d.insert("spanMs".into(), r2(dom_span_ms(p)));
        o.dom = Some(d);
    }
    if p.layout_reads + p.scroll_reads + p.style_reads + p.queries + p.style_flushes > 0 {
        o.reads = Some(wire::Reads {
            layout: f64::from(p.layout_reads),
            scroll: f64::from(p.scroll_reads),
            style: f64::from(p.style_reads),
            query: f64::from(p.queries),
            style_flushes: f64::from(p.style_flushes),
        });
    }
    if p.sync_layouts + p.sync_layout_refused > 0 {
        let by: std::collections::BTreeMap<String, f64> = SyncCaller::NAMES
            .iter()
            .zip(p.sync_by.iter())
            .filter(|(_, n)| **n > 0)
            .map(|(name, n)| (name.to_string(), f64::from(*n)))
            .collect();
        o.sync = Some(wire::Sync {
            n: f64::from(p.sync_layouts),
            ms: r2(p.sync_layout_ms),
            max_ms: r2(p.sync_layout_max_ms),
            refused: f64::from(p.sync_layout_refused),
            tail: f64::from(p.sync_tail),
            tail_free: f64::from(p.sync_tail_free),
            by,
        });
    }
    if p.observer_steps > 0 {
        o.observers = Some(observers_json(
            p.observer_steps,
            p.observer_rounds,
            p.observer_relayouts,
            p.observer_relayout_ms,
            p.observer_ms,
            p.observer_loop_errors,
        ));
    }
    if p.restyle_passes > 0 || p.recompiles > 0 || p.full_reasons.iter().any(|&n| n > 0) {
        let reasons: std::collections::BTreeMap<String, f64> = FullReason::NAMES
            .iter()
            .zip(p.full_reasons.iter())
            .filter(|(_, n)| **n > 0)
            .map(|(name, n)| (name.to_string(), f64::from(*n)))
            .collect();
        o.restyle = Some(wire::Restyle {
            n: f64::from(p.restyle_passes),
            full: f64::from(p.restyle_full),
            ms: r2(p.restyle_ms),
            max_ms: r2(p.restyle_max_ms),
            nodes: p.nodes_cascaded as f64,
            changed: p.nodes_changed as f64,
            match_ms: r2(p.match_ms),
            vars_ms: r2(p.vars_ms),
            fold_ms: r2(p.fold_ms),
            inline_ms: r2(p.inline_ms),
            store_ms: r2(p.store_ms),
            selectors: p.rules_tested as f64,
            recompiles: f64::from(p.recompiles),
            recompile_ms: r2(p.recompile_ms),
            why: reasons,
        });
    }
    if p.build_passes > 0 || f.drew {
        o.build = Some(wire::Build {
            n: f64::from(p.build_passes),
            ms: r2(p.build_ms),
            elements: p.elements_built as f64,
            render_ms: r2(f.render_ms),
            cache: vec![
                f64::from(p.cache_offers.saturating_sub(p.cached_renders)),
                f64::from(p.cached_renders),
                f64::from(p.cache_standdowns),
            ],
        });
    }
    if p.draw_passes > 0 {
        o.draw = Some(wire::Draw {
            n: f64::from(p.draw_passes),
            layout_req: r2(p.layout_req_ms),
            taffy: r2(p.taffy_ms),
            prepaint: r2(p.prepaint_ms),
            paint: r2(p.paint_ms),
        });
    }
    if f.shapes > 0 {
        o.text = Some(wire::Text {
            lookups: f.lookups as f64,
            shapes: f.shapes as f64,
            shape_ms: r2(f.shape_ms),
        });
    }
    if p.resample_sync + p.resample_async > 0 {
        o.resample = Some(wire::Resample {
            sync: f64::from(p.resample_sync),
            sync_ms: r2(p.resample_sync_ms),
            r#async: f64::from(p.resample_async),
        });
    }
    if p.fonts_registered > 0 {
        o.fonts = Some(wire::Fonts {
            registered: f64::from(p.fonts_registered),
            bytes: p.font_bytes as f64,
        });
    }
    if p.img_srcs > 0 {
        o.img_srcs = Some(f64::from(p.img_srcs));
    }
    o
}

fn observers_json(
    steps: u32,
    rounds: u32,
    relayouts: u32,
    relayout_ms: f32,
    ms: f32,
    loop_errors: u32,
) -> wire::Observers {
    wire::Observers {
        n: f64::from(steps),
        rounds: f64::from(rounds),
        relayouts: f64::from(relayouts),
        relayout_ms: r2(relayout_ms),
        ms: r2(ms),
        loop_errors: f64::from(loop_errors),
    }
}

fn summary(frames: &[Frame]) -> wire::Summary {
    let mut s = Totals::default();
    for f in frames {
        s.add(f);
    }
    let mut longest: Vec<&Frame> = frames.iter().collect();
    longest.sort_by(|a, b| {
        b.dur_ms
            .partial_cmp(&a.dur_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    longest.truncate(10);
    let over = |ms: f32| frames.iter().filter(|f| f.dur_ms > ms).count() as f64;
    let reasons: std::collections::BTreeMap<String, f64> = FullReason::NAMES
        .iter()
        .zip(s.full_reasons.iter())
        .map(|(name, n)| (name.to_string(), f64::from(*n)))
        .collect();
    let by: std::collections::BTreeMap<String, f64> = SyncCaller::NAMES
        .iter()
        .zip(s.sync_by.iter())
        .map(|(name, n)| (name.to_string(), f64::from(*n)))
        .collect();
    let dom: std::collections::BTreeMap<String, f64> = DomOp::NAMES
        .iter()
        .zip(s.dom.iter())
        .map(|(name, n)| (name.to_string(), *n as f64))
        .collect();
    wire::Summary {
        frames: frames.len() as f64,
        over16ms: over(16.7),
        over33ms: over(33.4),
        over100ms: over(100.0),
        sum_dur_ms: r2(s.dur),
        pump_ms: r2(s.pump),
        js_ms: r2(s.js),
        input_js_ms: r2(s.input_js),
        render_ms: r2(s.render),
        dom_ops: dom,
        layout_reads: s.layout_reads as f64,
        style_reads: s.style_reads as f64,
        style_flushes: s.style_flushes as f64,
        queries: s.queries as f64,
        sync: wire::SyncTotals {
            n: s.sync as f64,
            ms: r2(s.sync_ms),
            max_ms: r2(s.sync_max),
            refused: s.sync_refused as f64,
            tail: s.sync_tail as f64,
            tail_free: s.sync_tail_free as f64,
            max_per_frame: s.sync_per_frame_max as f64,
            by,
        },
        observers: observers_json(
            s.observer_steps,
            s.observer_rounds,
            s.observer_relayouts,
            s.observer_relayout_ms,
            s.observer_ms,
            s.observer_loop_errors,
        ),
        restyle: wire::RestyleTotals {
            n: s.restyles as f64,
            full: s.restyle_full as f64,
            ms: r2(s.restyle_ms),
            match_ms: r2(s.match_ms),
            nodes: s.nodes as f64,
            changed: s.changed as f64,
            recompiles: s.recompiles as f64,
            recompile_ms: r2(s.recompile_ms),
            why: reasons,
        },
        build: wire::BuildTotals {
            n: s.builds as f64,
            ms: r2(s.build_ms),
            elements: s.elements as f64,
        },
        draw: wire::Draw {
            n: s.draws as f64,
            layout_req: r2(s.layout_req),
            taffy: r2(s.taffy),
            prepaint: r2(s.prepaint),
            paint: r2(s.paint),
        },
        text: wire::Text {
            lookups: s.lookups as f64,
            shapes: s.shapes as f64,
            shape_ms: r2(s.shape_ms),
        },
        resample: wire::Resample {
            sync: s.resample_sync as f64,
            sync_ms: r2(s.resample_sync_ms),
            r#async: s.resample_async as f64,
        },
        fonts_registered: s.fonts as f64,
        img_srcs: s.img_srcs as f64,
        longest: longest
            .iter()
            .map(|f| {
                let p = &f.phases;
                wire::LongFrame {
                    t: round1(f.at_ms),
                    dur: r2(f.dur_ms),
                    pump: r2(f.pump_ms),
                    js: r2(f.js_ms),
                    input_js: r2(p.js_ms),
                    sync: f64::from(p.sync_layouts),
                    sync_ms: r2(p.sync_layout_ms),
                    restyle_ms: r2(p.restyle_ms),
                    restyle_full: f64::from(p.restyle_full),
                    recompile_ms: r2(p.recompile_ms),
                    build_ms: r2(p.build_ms),
                    draws: f64::from(p.draw_passes),
                    taffy: r2(p.taffy_ms),
                    prepaint: r2(p.prepaint_ms),
                    paint: r2(p.paint_ms),
                    shape_ms: r2(f.shape_ms),
                    dom: f64::from(dom_total(p)),
                    marks: f.marks.clone(),
                }
            })
            .collect(),
    }
}

#[derive(Default)]
struct Totals {
    dur: f32,
    pump: f32,
    js: f32,
    input_js: f32,
    render: f32,
    dom: [u64; DomOp::COUNT],
    layout_reads: u64,
    style_reads: u64,
    style_flushes: u64,
    queries: u64,
    sync: u64,
    sync_ms: f32,
    sync_max: f32,
    sync_refused: u64,
    sync_tail: u64,
    sync_tail_free: u64,
    sync_per_frame_max: u32,
    observer_steps: u32,
    observer_rounds: u32,
    observer_relayouts: u32,
    observer_relayout_ms: f32,
    observer_ms: f32,
    observer_loop_errors: u32,
    sync_by: [u32; SyncCaller::COUNT],
    restyles: u64,
    restyle_full: u64,
    restyle_ms: f32,
    match_ms: f32,
    nodes: u64,
    changed: u64,
    recompiles: u64,
    recompile_ms: f32,
    full_reasons: [u32; FullReason::COUNT],
    builds: u64,
    build_ms: f32,
    elements: u64,
    draws: u64,
    layout_req: f32,
    taffy: f32,
    prepaint: f32,
    paint: f32,
    lookups: u64,
    shapes: u64,
    shape_ms: f32,
    resample_sync: u64,
    resample_sync_ms: f32,
    resample_async: u64,
    fonts: u64,
    img_srcs: u64,
}

impl Totals {
    fn add(&mut self, f: &Frame) {
        let p = &f.phases;
        self.dur += f.dur_ms;
        self.pump += f.pump_ms;
        self.js += f.js_ms;
        self.input_js += p.js_ms;
        self.render += f.render_ms;
        for (a, b) in self.dom.iter_mut().zip(p.dom_ops.iter()) {
            *a += u64::from(*b);
        }
        self.layout_reads += u64::from(p.layout_reads);
        self.style_reads += u64::from(p.style_reads);
        self.style_flushes += u64::from(p.style_flushes);
        self.queries += u64::from(p.queries);
        self.sync += u64::from(p.sync_layouts);
        self.sync_ms += p.sync_layout_ms;
        self.sync_max = self.sync_max.max(p.sync_layout_max_ms);
        self.sync_refused += u64::from(p.sync_layout_refused);
        self.sync_tail += u64::from(p.sync_tail);
        self.sync_tail_free += u64::from(p.sync_tail_free);
        self.observer_steps += p.observer_steps;
        self.observer_rounds += p.observer_rounds;
        self.observer_relayouts += p.observer_relayouts;
        self.observer_relayout_ms += p.observer_relayout_ms;
        self.observer_ms += p.observer_ms;
        self.observer_loop_errors += p.observer_loop_errors;
        self.sync_per_frame_max = self.sync_per_frame_max.max(p.sync_layouts);
        for (a, b) in self.sync_by.iter_mut().zip(p.sync_by.iter()) {
            *a += *b;
        }
        self.restyles += u64::from(p.restyle_passes);
        self.restyle_full += u64::from(p.restyle_full);
        self.restyle_ms += p.restyle_ms;
        self.match_ms += p.match_ms;
        self.nodes += p.nodes_cascaded;
        self.changed += p.nodes_changed;
        self.recompiles += u64::from(p.recompiles);
        self.recompile_ms += p.recompile_ms;
        for (a, b) in self.full_reasons.iter_mut().zip(p.full_reasons.iter()) {
            *a += *b;
        }
        self.builds += u64::from(p.build_passes);
        self.build_ms += p.build_ms;
        self.elements += p.elements_built;
        self.draws += u64::from(p.draw_passes);
        self.layout_req += p.layout_req_ms;
        self.taffy += p.taffy_ms;
        self.prepaint += p.prepaint_ms;
        self.paint += p.paint_ms;
        self.lookups += f.lookups;
        self.shapes += f.shapes;
        self.shape_ms += f.shape_ms;
        self.resample_sync += u64::from(p.resample_sync);
        self.resample_sync_ms += p.resample_sync_ms;
        self.resample_async += u64::from(p.resample_async);
        self.fonts += u64::from(p.fonts_registered);
        self.img_srcs += u64::from(p.img_srcs);
    }
}

pub(crate) fn recording_start(cap: Option<usize>) -> Result<wire::Trace, String> {
    let limits = sk_runtime::redjs::profiling::Limits {
        frames: cap.unwrap_or(1200),
        ..Default::default()
    };
    let context = sk_runtime::JsRuntime::try_with(|runtime| runtime.ctx().raw() as usize);
    sk_tree::perf::set_tracing(true);
    let status = sk_runtime::redjs::profiling::start(limits, context);
    #[cfg(target_os = "windows")]
    gpui_platform_windows::set_frame_profiler(Some(
        gpui_platform_windows::FrameProfilerCallbacks {
            begin: native_profile_begin,
            end: sk_runtime::redjs::profiling::external_end,
        },
    ));
    Ok(wire::Trace::Status(recording_status_json(&status)))
}

pub(crate) fn recording_stop() -> Result<wire::Trace, String> {
    #[cfg(target_os = "windows")]
    gpui_platform_windows::set_frame_profiler(None);
    let status = sk_runtime::redjs::profiling::stop()
        .ok_or_else(|| "no frame recording exists".to_string())?;
    if !active() {
        sk_tree::perf::set_tracing(false);
    }
    Ok(wire::Trace::Status(recording_status_json(&status)))
}

pub(crate) fn recording_status() -> Result<wire::Trace, String> {
    let status =
        sk_runtime::redjs::profiling::status().unwrap_or(sk_runtime::redjs::profiling::Status {
            recording: false,
            session_id: 0,
            start_epoch_ms: 0.,
            limits: Default::default(),
            frame_count: 0,
            dropped_frames: 0,
            dropped_spans: 0,
        });
    Ok(wire::Trace::Status(recording_status_json(&status)))
}

pub(crate) fn cancel_recording() {
    #[cfg(target_os = "windows")]
    gpui_platform_windows::set_frame_profiler(None);
    NATIVE_PROFILE_WINDOW.with(|target| target.set(0));
    sk_runtime::redjs::profiling::clear();
    TRACE.with(|trace| {
        trace.borrow_mut().take();
    });
    sk_tree::perf::set_tracing(false);
}

pub(crate) fn frame_page(offset: usize, limit: usize) -> Result<wire::Trace, String> {
    let page = sk_runtime::redjs::profiling::frames(offset, limit)
        .ok_or_else(|| "no frame recording exists".to_string())?;
    Ok(wire::Trace::Frames(wire::FramePage {
        session_id: page.status.session_id as f64,
        recording: page.status.recording,
        total: page.total as f64,
        offset: page.offset as f64,
        next_offset: page.next_offset,
        frames: page.frames.iter().map(recording_frame_json).collect(),
    }))
}

pub(crate) fn frame_detail(
    frame_id: u64,
    offset: usize,
    limit: usize,
) -> Result<wire::Trace, String> {
    let page =
        sk_runtime::redjs::profiling::frame_detail(frame_id, offset, limit).ok_or_else(|| {
            "frame is unavailable (it may have been evicted by the recording limits)".to_string()
        })?;
    Ok(wire::Trace::Frame(wire::FrameDetail {
        session_id: page.session_id as f64,
        frame: recording_frame_json(&page.frame),
        offset: page.offset as f64,
        total: page.total as f64,
        next_offset: page.next_offset,
        truncated: page.truncated,
        spans: page.spans.iter().map(recording_span_json).collect(),
    }))
}

pub(crate) fn span_range(
    from_ms: f64,
    to_ms: f64,
    min_ms: f64,
    limit: usize,
) -> Result<wire::Trace, String> {
    let status = sk_runtime::redjs::profiling::status()
        .ok_or_else(|| "no frame recording exists".to_string())?;
    let mut spans = Vec::new();
    let mut truncated = false;
    let mut offset = Some(0);
    'pages: while let Some(at) = offset
        && let Some(page) = sk_runtime::redjs::profiling::frames(at, 240)
    {
        for frame in &page.frames {
            if frame.start_ms + frame.duration_ms < from_ms || frame.start_ms > to_ms {
                continue;
            }
            let mut detail = Some(0);
            while let Some(at) = detail
                && let Some(page) = sk_runtime::redjs::profiling::frame_detail(frame.id, at, 1000)
            {
                for span in page.spans.iter().filter(|s| {
                    s.duration_ms >= min_ms
                        && s.start_ms + s.duration_ms >= from_ms
                        && s.start_ms <= to_ms
                }) {
                    if spans.len() == limit {
                        truncated = true;
                        break 'pages;
                    }
                    let mut span = recording_span_json(span);
                    span.frame_id = Some(frame.id as f64);
                    spans.push(span);
                }
                detail = page.next_offset;
            }
        }
        offset = page.next_offset;
    }
    Ok(wire::Trace::Range(wire::SpanRange {
        session_id: status.session_id as f64,
        from_ms,
        to_ms,
        min_ms,
        truncated,
        spans,
    }))
}

fn milliseconds(value: f64) -> f64 {
    (value * 1000.).round() / 1000.
}
fn recording_status_json(status: &sk_runtime::redjs::profiling::Status) -> wire::Status {
    wire::Status {
        recording: status.recording,
        session_id: status.session_id as f64,
        start_epoch_ms: status.start_epoch_ms,
        frame_count: status.frame_count as f64,
        dropped_frames: status.dropped_frames as f64,
        dropped_spans: status.dropped_spans as f64,
        limits: wire::Limits {
            frames: status.limits.frames as f64,
            spans_per_frame: status.limits.spans_per_frame as f64,
            total_spans: status.limits.total_spans as f64,
        },
        timing: ("instrumented main-thread elapsed time; not GPU timestamps or sampled CPU cycles")
            .into(),
        coverage: wire::Coverage {
            javascript: "native-invoked callbacks and their host calls".into(),
            microtasks: "checkpoint batches; individual Promise reactions are not sampled".into(),
        },
    }
}
fn recording_frame_json(frame: &sk_runtime::redjs::profiling::FrameSummary) -> wire::RecordedFrame {
    wire::RecordedFrame {
        marks: if frame.categories.iter().any(|c| c.category == "user") {
            let mut labels = Vec::new();
            let mut offset = Some(0);
            while let Some(at) = offset
                && let Some(page) = sk_runtime::redjs::profiling::frame_detail(frame.id, at, 1000)
            {
                labels.extend(
                    page.spans
                        .into_iter()
                        .filter(|s| s.category == "user")
                        .map(|s| s.name),
                );
                offset = page.next_offset;
            }
            labels
        } else {
            vec![]
        },
        id: frame.id as f64,
        start_ms: milliseconds(frame.start_ms),
        duration_ms: milliseconds(frame.duration_ms),
        cpu_ms: milliseconds(frame.cpu_ms),
        span_count: frame.span_count as f64,
        dropped_spans: frame.dropped_spans as f64,
        categories: frame
            .categories
            .iter()
            .map(|category| wire::Category {
                category: category.category.into(),
                self_ms: milliseconds(category.self_ms),
                total_ms: milliseconds(category.total_ms),
                count: category.count as f64,
            })
            .collect(),
        hints: frame
            .hints
            .iter()
            .map(|hint| wire::Hint {
                code: hint.code.into(),
                severity: hint.severity.into(),
                message: hint.message.clone(),
                count: hint.count as f64,
                span_id: hint.span_id.map(|n| n as f64),
            })
            .collect(),
    }
}
fn recording_span_json(span: &sk_runtime::redjs::profiling::EventSpan) -> wire::Span {
    wire::Span {
        frame_id: None,
        id: span.id as f64,
        parent_id: span.parent_id.map(|v| v as f64),
        category: span.category.into(),
        name: span.name.clone(),
        start_ms: milliseconds(span.start_ms),
        duration_ms: milliseconds(span.duration_ms),
        self_ms: milliseconds(span.self_ms),
        depth: span.depth as f64,
        count: 1,
        callsite: span.callsite.as_ref().map(|s| wire::Callsite {
            kind: s.kind.into(),
            function: s.function.clone(),
            url: s.url.clone(),
            line: (s.line > 0).then_some(s.line),
            column: (s.column > 0).then_some(s.column),
        }),
        counters: span
            .counters
            .iter()
            .map(|(k, v)| (k.clone(), *v as f64))
            .collect(),
    }
}

pub(crate) fn set_recording_native_window(window: usize) {
    NATIVE_PROFILE_WINDOW.with(|target| target.set(window));
}
#[cfg(target_os = "windows")]
fn native_profile_begin(
    window: usize,
    category: &'static str,
    name: &'static str,
    file: &'static str,
    line: u32,
    column: u32,
) -> u64 {
    if !NATIVE_PROFILE_WINDOW.with(|target| target.get() != 0 && target.get() == window) {
        return 0;
    }
    sk_runtime::redjs::profiling::external_begin(category, name, file, line, column)
}

pub(crate) fn set_recording_window_id(window: u64) {
    sk_runtime::redjs::profiling::set_window_target(window);
}
