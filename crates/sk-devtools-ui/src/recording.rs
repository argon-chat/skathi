//! Saves the app's Performance recording to a file and shows one from a file beside the live one.
use super::*;
use crate::timeline::{frame_rows, span_rows, FrameRow, SpanRow, Timeline};
use sk_devtools_client::{recording as file, Failure};
use sk_devtools_proto::{
    recording::{Recording, Sample, FORMAT, MAX_SAMPLES, VERSION},
    trace,
};
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

/// Spans per request while saving: the app answers between frames.
const CHUNK: f64 = 6000.;

#[derive(Clone, Debug)]
pub enum RecOp {
    Save,
    SaveTo(PathBuf),
    Open,
    Load(PathBuf),
    Close,
    Dismiss,
}

/// Collects the whole recording from the app, page by page.
struct Saver {
    id: u64,
    path: PathBuf,
    status: trace::Status,
    app: Option<String>,
    samples: Vec<Sample>,
    frames: Vec<trace::RecordedFrame>,
    spans: Vec<trace::Span>,
    /// The frames whose spans have been asked for.
    asked: std::ops::Range<usize>,
}

pub struct Opened {
    pub name: String,
    pub samples: Vec<Sample>,
    /// The app's own timeline, put back when the file is closed.
    live: Timeline,
}

struct Loaded {
    app: Option<String>,
    frames: Vec<FrameRow>,
    spans: Vec<SpanRow>,
    samples: Vec<Sample>,
}

#[derive(Default)]
pub struct Recordings {
    /// The monitor's readings since the app's recording started.
    samples: VecDeque<Sample>,
    saver: Option<Saver>,
    saves: u64,
    loading: bool,
    pub opened: Option<Opened>,
    /// The outcome of the last save or open, and whether it failed.
    pub notice: Option<(bool, String)>,
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}
fn load(path: &std::path::Path) -> Result<Loaded, String> {
    let r = file::read(path).map_err(|e| e.to_string())?;
    let rows = |key: &str, value: serde_json::Result<Value>| {
        let mut page = json!({});
        page[key] = value.map_err(|e| e.to_string())?;
        Ok::<_, String>(page)
    };
    Ok(Loaded {
        app: r.app,
        frames: frame_rows(&rows("frames", serde_json::to_value(r.frames))?),
        spans: span_rows(&rows("spans", serde_json::to_value(r.spans))?),
        samples: r.samples,
    })
}

impl Inspector {
    /// The timeline of the app's recording, also while a file is on screen.
    pub fn app_timeline(&mut self) -> &mut Timeline {
        match &mut self.recordings.opened {
            Some(file) => &mut file.live,
            None => &mut self.timeline,
        }
    }
    pub fn can_save(&self) -> bool {
        let status = self.tools.get("trace");
        self.recordings.opened.is_none()
            && self.recordings.saver.is_none()
            && self.offline.is_none()
            && status["recording"] == false
            && count(&status["frameCount"]) > 0
    }
    pub fn recording_started(&mut self) {
        self.close_recording();
        self.recordings.samples.clear();
        self.recordings.notice = None;
    }
    pub fn sample(&mut self, data: &Value) {
        let status = self.tools.get("trace");
        if status["recording"] != true {
            return;
        }
        let start = status["startEpochMs"].as_f64().unwrap_or_default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0., |d| d.as_secs_f64() * 1000.);
        if let Ok(mut sample) = serde_json::from_value::<Sample>(data.clone()) {
            sample.at_ms = (now - start).max(0.);
            self.recordings.samples.push_back(sample);
            if self.recordings.samples.len() > MAX_SAMPLES {
                self.recordings.samples.pop_front();
            }
        }
    }
    pub fn close_recording(&mut self) {
        if let Some(file) = self.recordings.opened.take() {
            self.timeline = file.live;
        }
    }
    pub fn rec_op(&mut self, op: RecOp, cx: &mut Context<Self>) {
        match op {
            RecOp::Save => {
                let title = self.window_title().unwrap_or_default();
                let name: String = title
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '-' })
                    .take(48)
                    .collect();
                let name = name.trim_matches('-');
                let name = if name.is_empty() { "app" } else { name };
                let chosen = cx.prompt_for_new_path(
                    &std::env::home_dir().unwrap_or_default(),
                    Some(&format!("{name}-performance.json.gz")),
                );
                cx.spawn(async move |view, cx| {
                    if let Ok(Ok(Some(path))) = chosen.await {
                        let _ = view.update(cx, |v, cx| v.rec_op(RecOp::SaveTo(path), cx));
                    }
                })
                .detach();
            }
            RecOp::SaveTo(path) => self.save_recording(path),
            RecOp::Open => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Open recording".into()),
                });
                cx.spawn(async move |view, cx| {
                    if let Ok(Ok(Some(paths))) = chosen.await
                        && let Some(path) = paths.into_iter().next()
                    {
                        let _ = view.update(cx, |v, cx| v.rec_op(RecOp::Load(path), cx));
                    }
                })
                .detach();
            }
            RecOp::Load(path) => {
                self.recordings.notice = None;
                self.recordings.loading = true;
                let name = file_name(&path);
                let task = cx.background_spawn(async move { load(&path) });
                cx.spawn(async move |view, cx| {
                    let result = task.await;
                    let _ = view.update(cx, |v, cx| {
                        v.recordings.loading = false;
                        match result {
                            Ok(file) => v.show_recording(name, file),
                            Err(e) => v.recordings.notice = Some((true, format!("{name}: {e}"))),
                        }
                        cx.notify()
                    });
                })
                .detach();
            }
            RecOp::Close => self.close_recording(),
            RecOp::Dismiss => self.recordings.notice = None,
        }
        cx.notify()
    }
    fn show_recording(&mut self, name: String, file: Loaded) {
        self.close_recording();
        let mut timeline = Timeline::file(file.frames, file.spans);
        timeline.tab = self.timeline.tab;
        self.recordings.opened = Some(Opened {
            name: match file.app {
                Some(app) => format!("{app} · {name}"),
                None => name,
            },
            samples: file.samples,
            live: std::mem::replace(&mut self.timeline, timeline),
        });
    }

    fn save_recording(&mut self, path: PathBuf) {
        let status = serde_json::from_value(self.tools.get("trace").clone());
        let (true, Ok(status)) = (self.can_save(), status) else {
            self.recordings.notice = Some((true, "There is no finished recording to save.".into()));
            return;
        };
        self.recordings.saves += 1;
        self.recordings.notice = None;
        self.recordings.saver = Some(Saver {
            id: self.recordings.saves,
            path,
            app: self.window_title(),
            samples: self.recordings.samples.iter().copied().collect(),
            status,
            frames: vec![],
            spans: vec![],
            asked: 0..0,
        });
        self.save_request(tools::frame_page(0));
    }
    fn save_request(&self, mut req: Value) {
        req["save"] = self.recordings.saves.into();
        self.client.request(req)
    }
    fn save_failed(&mut self, why: &str) {
        self.recordings.saver = None;
        self.recordings.notice = Some((true, format!("The recording was not saved. {why}")));
    }
    pub fn save_interrupted(&mut self) {
        if self.recordings.saver.is_some() {
            self.save_failed("The app disconnected.")
        }
    }
    pub fn save_reply(
        &mut self,
        req: &Value,
        result: Result<Value, Failure>,
        cx: &mut Context<Self>,
    ) {
        let Some(saver) = self.recordings.saver.as_mut() else {
            return;
        };
        if req["save"].as_u64() != Some(saver.id) {
            return;
        }
        let data = match result {
            Ok(data) => data,
            Err(e) => return self.save_failed(&sentence(&e.message)),
        };
        if data["sessionId"].as_f64() != Some(saver.status.session_id) {
            return self.save_failed("Another recording has started in the app.");
        }
        let parsed = if req["op"] == "frames" {
            serde_json::from_value::<trace::FramePage>(data).map(|page| {
                saver.frames.extend(page.frames);
                page.next_offset
            })
        } else {
            serde_json::from_value::<trace::SpanRange>(data).map(|range| {
                // The range also touches the frames on either side.
                let ids = saver.frames[saver.asked.start].id..=saver.frames[saver.asked.end - 1].id;
                saver.spans.extend(
                    range
                        .spans
                        .into_iter()
                        .filter(|s| s.frame_id.is_some_and(|id| ids.contains(&id))),
                );
                None
            })
        };
        match parsed {
            Err(e) => return self.save_failed(&sentence(&e.to_string())),
            Ok(Some(next)) => return self.save_request(tools::frame_page(next as u64)),
            Ok(None) => {}
        }
        let start = saver.asked.end;
        let mut end = start;
        let mut spans = 0.;
        while end < saver.frames.len() && (end == start || spans < CHUNK) {
            spans += saver.frames[end].span_count;
            end += 1;
        }
        if end > start {
            saver.asked = start..end;
            let last = &saver.frames[end - 1];
            // Times on the wire are rounded to a microsecond.
            let request = json!({
                "cmd": "trace", "op": "spans", "limit": 50000,
                "fromMs": saver.frames[start].start_ms - 0.001,
                "toMs": last.start_ms + last.duration_ms + 0.001,
            });
            return self.save_request(request);
        }
        let Some(saver) = self.recordings.saver.take() else {
            return;
        };
        let name = file_name(&saver.path);
        let task = cx.background_spawn(async move {
            file::write(
                &saver.path,
                &Recording {
                    format: FORMAT.into(),
                    version: VERSION,
                    app: saver.app,
                    status: saver.status,
                    frames: saver.frames,
                    spans: saver.spans,
                    samples: saver.samples,
                },
            )
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |v, cx| {
                match result {
                    Ok(()) => {
                        let text = format!(
                            "Saved to {name}. It can contain window titles, markers, messages, \
                             file paths and URLs from the app. Check them before you share it."
                        );
                        v.recordings.notice = Some((false, text))
                    }
                    Err(e) => v.save_failed(&sentence(&e.to_string())),
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub fn recording_state(&self) -> Value {
        let r = &self.recordings;
        json!({
            "file": r.opened.as_ref().map(|f| &f.name),
            "samples": r.opened.as_ref().map_or(r.samples.len(), |f| f.samples.len()),
            "saving": r.saver.is_some(), "loading": r.loading,
            "failed": r.notice.as_ref().map(|n| n.0), "notice": r.notice.as_ref().map(|n| &n.1),
        })
    }
    /// Saving and opening, at the end of the Performance toolbar.
    pub fn recording_buttons(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let button = |glyph, label, tip: &str, op| {
            self.tip(self.icon_button(glyph, label, Action::Rec(op), cx), tip)
        };
        row()
            .gap_1()
            .child(self.divider())
            .child(button(
                Icon::Folder,
                "Open recording",
                "Open a saved recording",
                RecOp::Open,
            ))
            .when(self.can_save(), |r| {
                r.child(button(
                    Icon::Save,
                    "Save recording",
                    "Save this recording to a file",
                    RecOp::Save,
                ))
            })
            .when(
                self.recordings.saver.is_some() || self.recordings.loading,
                |r| {
                    r.child(div().text_color(t.muted).child(if self.recordings.loading {
                        "Opening…"
                    } else {
                        "Saving…"
                    }))
                },
            )
    }
    pub fn recording_strips(&self, cx: &Context<Self>) -> Vec<Div> {
        let t = self.theme;
        let strip = |glyph: Icon, color: Hsla, text: String, label: &str, op: RecOp| {
            row()
                .min_h(px(28.))
                .px_3()
                .gap_2()
                .border_b_1()
                .border_color(t.border)
                .bg(color.opacity(0.08))
                .child(icon(glyph).size(px(14.)).text_color(color))
                .child(div().flex_1().min_w_0().py_1().child(self.selectable(text)))
                .child(self.tip(
                    self.icon_button(Icon::Close, label, Action::Rec(op), cx),
                    label,
                ))
        };
        let file = self.recordings.opened.as_ref().map(|file| {
            strip(
                Icon::File,
                t.accent,
                file.name.clone(),
                "Close recording",
                RecOp::Close,
            )
        });
        let notice = self
            .recordings
            .notice
            .as_ref()
            .map(|(failed, text)| match failed {
                true => strip(
                    Icon::Error,
                    t.error,
                    text.clone(),
                    "Dismiss",
                    RecOp::Dismiss,
                ),
                false => strip(
                    Icon::Check,
                    t.success,
                    text.clone(),
                    "Dismiss",
                    RecOp::Dismiss,
                ),
            });
        file.into_iter().chain(notice).collect()
    }
}
