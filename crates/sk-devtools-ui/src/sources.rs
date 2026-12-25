//! The Sources panel: the app's files, breakpoints, and what a pause shows. The debugger is off in the
//! app until something is to stop it, because an app with it on runs slower.

mod elements;
mod highlight;
mod view;
mod watch;

use super::*;
use elements::ElementStop;
use gpui::Task;
use sk_devtools_client::Failure;
use sk_devtools_proto::debug::{self as proto, FEATURE};
use sk_editor::{EditorValue, LineDecoration};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, SystemTime},
};

pub const SOURCES: usize = 8;
/// The scroll area of the code; each file keeps its own place.
const CODE: &str = "code";
const LINE: f32 = 18.;
const LONGEST_LINE: usize = 5000;
const LARGEST_COLOURED: usize = 512 * 1024;
const TICK: Duration = Duration::from_millis(500);
/// The window's context.
const MAIN: &str = "main";
/// A step shorter than this does not take the pause off the screen.
const STEP_GRACE: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Stop,
    When(String),
    Log(String),
}

#[derive(Clone, Debug)]
struct Breakpoint {
    id: u64,
    /// A module's id, or the URL of a script that is none.
    url: String,
    line: u32,
    kind: Kind,
    on: bool,
    /// What the app made of it.
    set: Option<proto::Breakpoint>,
    failed: Option<String>,
}
impl Breakpoint {
    /// The line it stops in: a line without code stands for a later one.
    fn shown(&self) -> u32 {
        let places = self.set.iter().flat_map(|set| &set.places);
        let mut lines = places.map(|place| place.line).peekable();
        match lines.peek().copied() {
            Some(first) if !lines.any(|line| line == self.line) => first,
            _ => self.line,
        }
    }
    fn problem(&self) -> Option<&str> {
        let set = self.set.as_ref();
        self.failed
            .as_deref()
            .or_else(|| set?.error.as_deref())
            .or_else(|| set?.note.as_deref())
    }
}

/// A file as the app knows it: a module by its id, any other script also by its number in a context.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub url: String,
    pub script: Option<(String, u32)>,
}
impl File {
    fn module(url: &str) -> Self {
        Self {
            url: url.into(),
            script: None,
        }
    }
}

/// What the debugger does in the context on screen, or in another one.
#[derive(Clone, Debug, Default)]
struct Elsewhere {
    requested: bool,
    refusal: Option<String>,
    paused: Option<proto::Paused>,
}

struct Open {
    file: File,
    /// Whose version of it this is: a worker may still run an older one.
    context: String,
    /// Its path on this disk.
    path: Option<String>,
    /// The text is on screen, or why it is not.
    loaded: Option<Result<(), String>>,
    /// The text came from the app and not from the disk.
    running: bool,
    outdated: bool,
    /// Why the lines are those of the code the app runs.
    unmapped: Option<String>,
    lines: u32,
    cut: bool,
    reveal: Option<u32>,
    /// The line a link or a breakpoint led to.
    found: Option<u32>,
    modified: Option<SystemTime>,
}

#[derive(Default)]
pub struct SourcesView {
    /// What the app's breakpoints are saved under.
    app: String,
    root: PathBuf,
    modules: Vec<String>,
    manifest: Option<SystemTime>,
    scripts: Vec<proto::Script>,
    /// The source files of a packaged app's workers.
    worker_files: Vec<String>,
    closed: HashSet<String>,
    open: Option<Open>,
    /// The debugger is to be on. `kept`: a person asked for that, and not only a breakpoint.
    on: bool,
    kept: bool,
    exceptions: Exceptions,
    breakpoints: Vec<Breakpoint>,
    elements: Vec<ElementStop>,
    last_id: u64,
    watches: watch::Watches,
    /// Closed sections beside the code.
    folded: HashSet<String>,
    /// What can run JavaScript, and the one that the rest of this is about.
    contexts: Vec<proto::Context>,
    context: String,
    elsewhere: HashMap<String, Elsewhere>,
    requested: bool,
    /// The program around the app refused the last pause.
    refusal: Option<String>,
    paused: Option<proto::Paused>,
    /// How many pauses there were. The app numbers its own from 1 again when the debugger is turned on.
    pauses: u64,
    stepping: bool,
    /// The pause on screen is over, and the step that ended it is likely to lead to the next.
    ended: bool,
    stack: Option<proto::Stack>,
    scopes: Option<proto::Scopes>,
    properties: HashMap<String, proto::Properties>,
    /// Groups of frames that are not the app's, by their first.
    unfolded: HashSet<u32>,
    /// Scopes and values that are not as they start, by path.
    flipped: HashSet<String>,
    /// Commands a pause interrupted; their results come with its end.
    interrupted: Vec<Value>,
    /// A command was refused in this pause, so a panel may show old data after it.
    refused: bool,
    marked: Option<(u32, bool)>,
    drawn: Option<(Option<(u32, bool)>, Option<u32>)>,
    /// A pause waits for the box at a line to close before it shows another line.
    held: bool,
    hover: Option<u32>,
    /// The list of breakpoints is shown without a limit to its height.
    whole_list: bool,
    pub narrow: bool,
    watching: bool,
}

impl SourcesView {
    pub fn new() -> Self {
        Self {
            context: MAIN.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Exceptions {
    #[default]
    None,
    Uncaught,
    All,
}
impl Exceptions {
    const ALL: [(Self, &str, &str); 3] = [
        (Self::None, "none", "Exceptions: off"),
        (Self::Uncaught, "uncaught", "Exceptions: uncaught"),
        (Self::All, "all", "Exceptions: all"),
    ];
    fn names(self) -> (&'static str, &'static str) {
        let found = Self::ALL.iter().find(|(mode, ..)| *mode == self);
        found.map_or(("none", ""), |(_, mode, label)| (mode, label))
    }
}

#[derive(Clone, Debug)]
pub enum SourceOp {
    Open(File, Option<u32>),
    Folder(String),
    /// The gutter of the open file.
    Toggle(u32),
    ToggleHere,
    LineMenu(u32),
    /// Asks for a condition, or with `true` for what to print.
    Edit(u32, bool),
    /// Stops before that part of an element changes.
    Element(u32, &'static str),
    Remove(u64),
    RemoveAll,
    Turn(u64, bool),
    Reveal(u64),
    Debugger(bool),
    Exceptions(Exceptions),
    Context(String),
    /// Asks for the symbols folder of a packaged app.
    Symbols,
    UseSymbols(PathBuf),
    Go,
    Step(&'static str),
    Frame(u32),
    Frames(u32),
    Flip(String, Option<String>),
    ShowPause,
    Section(&'static str),
    /// Opens the field of a watch, or of a new one.
    Watch(Option<u64>),
    SaveWatch,
    LeaveWatch,
    Unwatch(u64),
}

/// What the builder of `sk dev` says of the app, and the name its breakpoints are saved under.
fn app_of(slot: &Path) -> (String, PathBuf, Vec<String>) {
    let text = std::fs::read(slot.join("manifest.json")).ok();
    let manifest: Value = text
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    let Some(home) = manifest["appRoot"].as_str().map(PathBuf::from) else {
        // A packaged app has a slot of its own in each run, in a folder with its name.
        let name = slot.parent().unwrap_or(slot).to_string_lossy();
        return (name.into_owned(), PathBuf::new(), vec![]);
    };
    // A module's id is its path from the workspace, which can be above the app.
    let entry = manifest["entry"].as_str().unwrap_or_default();
    let root = home.ancestors().find(|dir| dir.join(entry).is_file());
    let root = root.unwrap_or(&home).to_owned();
    let lists = ["modules", "workerModules"];
    let ids = lists.iter().flat_map(|list| array(&manifest[list]));
    let own = ids
        .filter_map(Value::as_str)
        .filter(|id| !id.contains("node_modules") && root.join(id).is_file());
    let mut own: Vec<_> = own.map(str::to_owned).collect();
    own.sort();
    own.dedup();
    (home.to_string_lossy().into_owned(), root, own)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn store() -> Option<PathBuf> {
    Some(settings::path()?.with_file_name("breakpoints.json"))
}
fn stored() -> Value {
    let text = store().and_then(|path| std::fs::read(path).ok());
    text.and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}
fn to_json(breakpoints: &[Breakpoint]) -> Value {
    let one = |b: &Breakpoint| {
        let mut v = json!({"url": b.url, "line": b.line, "on": b.on});
        match &b.kind {
            Kind::Stop => {}
            Kind::When(text) => v["condition"] = (**text).into(),
            Kind::Log(text) => v["log"] = (**text).into(),
        }
        v
    };
    breakpoints.iter().map(one).collect()
}
fn from_json(saved: &Value) -> Vec<Breakpoint> {
    let one = |v: &Value| {
        let text = |key: &str| v[key].as_str().map(str::to_owned);
        Some(Breakpoint {
            id: 0,
            url: text("url")?,
            line: v["line"].as_u64().filter(|n| *n > 0)?.try_into().ok()?,
            kind: match (text("condition"), text("log")) {
                (Some(condition), _) => Kind::When(condition),
                (_, Some(log)) => Kind::Log(log),
                _ => Kind::Stop,
            },
            on: v["on"] != false,
            set: None,
            failed: None,
        })
    };
    array(saved).iter().filter_map(one).collect()
}

/// The folder all of the paths are in, with its slash.
fn common_folder<'a>(mut paths: impl Iterator<Item = &'a str>) -> &'a str {
    let folder = |path: &'a str| &path[..path.rfind('/').map_or(0, |at| at + 1)];
    let mut common = paths.next().map_or("", folder);
    for path in paths {
        while !path.starts_with(common) {
            common = folder(&common[..common.len() - 1]);
        }
    }
    common
}

/// Cuts lines that are too long to draw. Whether it cut one.
fn cut(text: &str) -> (String, bool) {
    let mut any = false;
    let lines = text.split('\n').map(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.len() <= LONGEST_LINE {
            return line;
        }
        any = true;
        &line[..line.floor_char_boundary(LONGEST_LINE)]
    });
    let lines: Vec<_> = lines.collect();
    (lines.join("\n"), any)
}

impl Inspector {
    fn debug(&self, op: &str, mut req: Value) {
        req["cmd"] = FEATURE.into();
        req["op"] = op.into();
        self.client.request(req)
    }
    /// For the context on screen.
    fn debug_here(&self, op: &str, mut req: Value) {
        req["context"] = (*self.sources.context).into();
        self.debug(op, req)
    }
    /// For what makes sense only in the pause on screen.
    fn debug_pause(&self, op: &str, mut req: Value) {
        if let Some(paused) = &self.sources.paused {
            req["pause"] = paused.pause.into();
            self.debug_here(op, req)
        }
    }
    pub fn debugs(&self) -> bool {
        self.has(FEATURE)
    }
    fn why_no_debugger(&self) -> Option<String> {
        if self.debugs() || self.version == 0 {
            None
        } else if let Some(why) = &self.target.no_debugger {
            Some(sentence(why))
        } else if cfg!(target_os = "linux") {
            Some("Debugging works on Windows and macOS only.".into())
        } else {
            Some(
                "This app cannot be debugged: its Skathi is older or was built without the debugger."
                    .into(),
            )
        }
    }
    pub fn paused(&self) -> Option<&proto::Paused> {
        self.sources.paused.as_ref()
    }
    /// Whether the window stands still.
    fn window_paused(&self) -> bool {
        self.paused_at(MAIN).is_some()
    }
    fn paused_at(&self, context: &str) -> Option<&proto::Paused> {
        if context == self.sources.context {
            return self.paused();
        }
        self.sources.elsewhere.get(context)?.paused.as_ref()
    }
    /// The function whose variables an evaluation of the console sees during a pause.
    pub fn paused_in(&self) -> Option<String> {
        let context = Some(&*self.source).filter(|source| !source.is_empty());
        let context = context.unwrap_or(MAIN);
        let paused = self.paused_at(context)?;
        let frame = self
            .selected_frame()
            .filter(|_| context == self.sources.context);
        Some(named(frame.map_or(&paused.function, |f| &f.function)))
    }
    /// What a person knows a context by.
    fn context_name(&self, context: &str) -> String {
        let known = self.sources.contexts.iter().find(|c| c.context == context);
        let label = known.map(|c| &*c.label).filter(|label| !label.is_empty());
        let name = match context.split_once(':') {
            Some(("worker", id)) => format!("Worker {id}"),
            Some(("isolate", id)) => format!("Isolate {id}"),
            _ => "Window".to_owned(),
        };
        label.map_or(name.clone(), |label| format!("{name} · {label}"))
    }
    fn selected_frame(&self) -> Option<&proto::Frame> {
        let now = self.paused()?.pause;
        // Until the next one arrives, the calls of the last pause stay on screen.
        let stack = self.sources.stack.as_ref().filter(|s| s.pause == now)?;
        stack.frames.iter().find(|f| f.frame == stack.selected)
    }

    // -- the connection -----------------------------------------------------------------------------

    pub fn sources_connected(&mut self, cx: &mut Context<Self>) {
        self.engine_gone();
        let slot = self.client.slot().to_owned();
        let v = &mut self.sources;
        v.manifest = modified(&slot.join("manifest.json"));
        let app;
        (app, v.root, v.modules) = app_of(&slot);
        if v.app != app {
            let saved = &stored()[&app];
            v.breakpoints = from_json(&saved["breakpoints"]);
            for (i, b) in v.breakpoints.iter_mut().enumerate() {
                b.id = i as u64 + 1;
            }
            v.elements = elements::from_json(&saved["elements"]);
            for (i, stop) in v.elements.iter_mut().enumerate() {
                stop.id = (v.breakpoints.len() + i) as u64 + 1;
            }
            v.last_id = (v.breakpoints.len() + v.elements.len()) as u64;
            let any = v.breakpoints.iter().any(|b| b.on) || v.elements.iter().any(|e| e.active);
            v.on = saved["on"] != false && any;
            v.watches.load(&saved["watches"]);
            let folded = array(&saved["folded"]).iter().filter_map(Value::as_str);
            v.folded = folded.map(str::to_owned).collect();
            v.app = app;
            v.open = None;
            if self.breakpoint_prompt().is_some() {
                self.menu = None
            }
        }
        if self.sources.on && self.debugs() {
            self.turn(true)
        }
        self.load_open(cx);
    }
    pub fn sources_offline(&mut self) {
        self.engine_gone();
    }
    /// Forgets what belongs to a run of the app.
    fn engine_gone(&mut self) {
        let v = &mut self.sources;
        v.scripts.clear();
        v.worker_files.clear();
        v.interrupted.clear();
        v.contexts.clear();
        v.elsewhere.clear();
        v.elements.retain(|stop| stop.selector.is_some());
        v.elements.iter_mut().for_each(ElementStop::unset);
        v.watches.asked.clear();
        v.requested = false;
        v.refusal = None;
        v.refused = false;
        for b in &mut v.breakpoints {
            (b.set, b.failed) = (None, None);
        }
        if let Some(open) = &mut v.open {
            open.outdated = false;
        }
        self.pause_over();
        self.sources.context = MAIN.into();
    }
    fn save_app(&self) {
        let (Some(path), v) = (store(), &self.sources) else {
            return;
        };
        let mut all = stored();
        if !all.is_object() {
            all = json!({});
        }
        // Another inspector may have written for its app.
        let elements = elements::to_json(&v.elements);
        if v.breakpoints.is_empty()
            && array(&elements).is_empty()
            && v.watches.list.is_empty()
            && v.folded.is_empty()
        {
            all.as_object_mut().map(|all| all.remove(&v.app));
        } else {
            all[&v.app] = json!({
                "on": v.on, "breakpoints": to_json(&v.breakpoints), "elements": elements,
                "watches": v.watches.saved(), "folded": v.folded,
            });
        }
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        if let Err(e) = made.and_then(|()| std::fs::write(&path, format!("{all:#}\n"))) {
            eprintln!("Cannot save breakpoints to {}: {e}", path.display());
        }
    }

    // -- the debugger ----------------------------------------------------------------------------------

    fn turn(&mut self, on: bool) {
        self.sources.on = on;
        if !on {
            self.sources.kept = false;
            self.sources.exceptions = Exceptions::None;
            self.sources.scripts.clear();
            self.sources.worker_files.clear();
            for b in &mut self.sources.breakpoints {
                (b.set, b.failed) = (None, None);
            }
            for stop in &mut self.sources.elements {
                stop.set = None;
            }
            return self.debug("detach", json!({}));
        }
        self.debug("enable", json!({}));
        if self.sources.exceptions != Exceptions::None {
            let mode = self.sources.exceptions.names().0;
            self.debug("exceptions", json!({"mode": mode}));
        }
        for i in 0..self.sources.breakpoints.len() {
            self.set_breakpoint(i)
        }
        for i in 0..self.sources.elements.len() {
            self.set_element(i)
        }
        self.debug("scripts", json!({}));
    }
    fn need_debugger(&mut self, cx: &mut Context<Self>) {
        if !self.sources.on {
            self.turn(true);
            self.load_open(cx)
        }
    }
    /// Turns the debugger off once nothing is left that only it can do.
    fn settle(&mut self) {
        let v = &self.sources;
        let mut others = v.elsewhere.values();
        let wanted = v.kept
            || v.paused.is_some()
            || v.requested
            || others.any(|at| at.requested || at.paused.is_some())
            || v.exceptions != Exceptions::None
            || v.breakpoints.iter().any(|b| b.on)
            || v.elements.iter().any(|stop| stop.active);
        if v.on && !wanted {
            self.turn(false)
        }
    }
    fn set_breakpoint(&mut self, i: usize) {
        let b = &self.sources.breakpoints[i];
        if !b.on || !self.sources.on || !self.debugs() {
            return;
        }
        let mut req = json!({"url": b.url, "line": b.line, "local": b.id});
        match &b.kind {
            Kind::Stop => {}
            Kind::When(text) => req["condition"] = (**text).into(),
            Kind::Log(text) => req["log"] = (**text).into(),
        }
        self.debug("break", req)
    }
    fn unset(&self, b: &Breakpoint) {
        if let Some(set) = &b.set {
            self.debug("unbreak", json!({"breakpoint": set.breakpoint}))
        }
    }
    /// Removes what is on the line and sets `kind` there, if any.
    fn replace(&mut self, line: u32, kind: Option<Kind>, cx: &mut Context<Self>) {
        let Some(url) = self.sources.open.as_ref().map(|o| o.file.url.clone()) else {
            return;
        };
        let mut asked = line;
        while let Some(i) = self.breakpoint_at(line) {
            let old = self.sources.breakpoints.remove(i);
            asked = old.line;
            self.unset(&old);
        }
        if let Some(kind) = kind {
            self.sources.last_id += 1;
            self.sources.breakpoints.push(Breakpoint {
                id: self.sources.last_id,
                url,
                line: asked,
                kind,
                on: true,
                set: None,
                failed: None,
            });
            self.sources
                .breakpoints
                .sort_by(|a, b| (&a.url, a.line).cmp(&(&b.url, b.line)));
            if self.sources.on || !self.debugs() {
                let last = self.sources.last_id;
                let at = self.sources.breakpoints.iter().position(|b| b.id == last);
                self.set_breakpoint(at.unwrap_or_default())
            } else {
                self.need_debugger(cx)
            }
        }
        self.settle();
        self.save_app()
    }
    fn breakpoint_at(&self, line: u32) -> Option<usize> {
        let open = self.sources.open.as_ref()?;
        let mut all = self.sources.breakpoints.iter();
        all.position(|b| b.url == open.file.url && b.shown() == line)
    }

    pub fn source_op(&mut self, op: SourceOp, w: &mut Window, cx: &mut Context<Self>) {
        match op {
            SourceOp::Open(file, line) => {
                if self.panel != SOURCES {
                    self.act(Action::Panel(SOURCES), w, cx)
                }
                self.find_line(file, line, cx)
            }
            SourceOp::ShowPause => {
                self.act(Action::Panel(SOURCES), w, cx);
                self.show_frame(cx)
            }
            SourceOp::Folder(name) => {
                if !self.sources.closed.remove(&name) {
                    self.sources.closed.insert(name);
                }
            }
            SourceOp::ToggleHere => {
                let core = self.code_text.core.borrow();
                let line = core.doc().line_at(core.selection().head) as u32 + 1;
                drop(core);
                self.source_op(SourceOp::Toggle(line), w, cx)
            }
            SourceOp::Section(name) => {
                if !self.sources.folded.remove(name) {
                    self.sources.folded.insert(name.into());
                }
                self.save_app()
            }
            SourceOp::Watch(id) => self.edit_watch(id, w, cx),
            SourceOp::SaveWatch => {
                self.save_watch(cx);
                self.focus.focus(w, cx)
            }
            SourceOp::LeaveWatch => {
                self.sources.watches.editing = None;
                self.focus.focus(w, cx)
            }
            SourceOp::Unwatch(id) => {
                let watches = &mut self.sources.watches;
                watches.list.retain(|w| w.id != id);
                watches.editing.take_if(|of| *of == Some(id));
                self.save_app()
            }
            _ if !self.debugs() => {}
            SourceOp::Toggle(line) => {
                let there = self.breakpoint_at(line).is_some();
                self.replace(line, (!there).then_some(Kind::Stop), cx)
            }
            SourceOp::LineMenu(line) => {
                let edit = |label: &str, log| {
                    let op = SourceOp::Edit(line, log);
                    (label.to_owned(), Action::Debug(op))
                };
                let mut items = vec![];
                match self.breakpoint_at(line) {
                    None => {
                        let toggle = Action::Debug(SourceOp::Toggle(line));
                        items.push(("Add breakpoint".to_owned(), toggle));
                        items.push(edit("Add conditional breakpoint…", false));
                        items.push(edit("Add logpoint…", true));
                    }
                    Some(i) => {
                        let b = &self.sources.breakpoints[i];
                        items.push(edit("Edit condition…", false));
                        items.push(edit("Edit logpoint…", true));
                        let turn = SourceOp::Turn(b.id, !b.on);
                        let label = if b.on { "Turn off" } else { "Turn on" };
                        items.push((label.to_owned(), Action::Debug(turn)));
                        let remove = Action::Debug(SourceOp::Remove(b.id));
                        items.push(("Remove breakpoint".to_owned(), remove));
                    }
                }
                self.open_menu(items)
            }
            SourceOp::Edit(line, log) => {
                let there = self.breakpoint_at(line);
                let text = match there.map(|i| &self.sources.breakpoints[i].kind) {
                    Some(Kind::When(text)) if !log => text.clone(),
                    Some(Kind::Log(text)) if log => text.clone(),
                    _ => String::new(),
                };
                let title = if log {
                    "Print to the console and do not stop"
                } else {
                    "Stop only when this is true"
                };
                let id = there.map(|i| self.sources.breakpoints[i].id);
                let req = json!({"cmd": "breakpoint", "line": line, "log": log, "id": id});
                if let Some(open) = &mut self.sources.open {
                    open.reveal = Some(line)
                }
                self.act(Action::Prompt(title, req, text), w, cx)
            }
            SourceOp::Element(node, on) => self.stop_at_element(node, on, cx),
            SourceOp::Remove(id) => {
                self.remove_element(id);
                if let Some(i) = self.sources.breakpoints.iter().position(|b| b.id == id) {
                    let old = self.sources.breakpoints.remove(i);
                    self.unset(&old);
                    self.settle();
                    self.save_app()
                }
            }
            SourceOp::RemoveAll => {
                for old in std::mem::take(&mut self.sources.breakpoints) {
                    self.unset(&old)
                }
                for old in std::mem::take(&mut self.sources.elements) {
                    self.unset_element(&old)
                }
                self.settle();
                self.save_app()
            }
            SourceOp::Turn(id, on) => {
                self.turn_element(id, on, cx);
                let Some(i) = self.sources.breakpoints.iter().position(|b| b.id == id) else {
                    return;
                };
                let old = self.sources.breakpoints[i].clone();
                self.unset(&old);
                // A late reply for the old one is not taken for the new one.
                self.sources.last_id += 1;
                let b = &mut self.sources.breakpoints[i];
                (b.id, b.on, b.set, b.failed) = (self.sources.last_id, on, None, None);
                if on && !self.sources.on {
                    self.need_debugger(cx)
                } else {
                    self.set_breakpoint(i)
                }
                self.settle();
                self.save_app()
            }
            SourceOp::Reveal(id) => {
                if let Some(stop) = self.sources.elements.iter().find(|stop| stop.id == id) {
                    self.issue_op(crate::issues::IssueOp::Reveal(stop.node, None), cx)
                }
                if let Some(b) = self.sources.breakpoints.iter().find(|b| b.id == id) {
                    let line = b.shown();
                    let script = self.sources.scripts.iter().find(|s| s.url == b.url);
                    let script = script.map(|s| (MAIN.to_owned(), s.script));
                    let places = b.set.iter().flat_map(|set| &set.places);
                    let place = places
                        .filter(|p| p.url == b.url && p.module.is_none())
                        .map(|p| (p.context.clone().unwrap_or(MAIN.into()), p.script));
                    let file = File {
                        url: b.url.clone(),
                        script: script.or(place.last()),
                    };
                    self.find_line(file, Some(line), cx)
                }
            }
            SourceOp::Debugger(on) => {
                self.sources.kept = on;
                self.turn(on);
                self.load_open(cx);
                self.save_app()
            }
            SourceOp::Exceptions(mode) => {
                self.sources.exceptions = mode;
                if self.sources.on {
                    self.debug("exceptions", json!({"mode": mode.names().0}));
                    self.settle()
                } else if mode != Exceptions::None {
                    self.need_debugger(cx)
                }
            }
            SourceOp::Context(name) => {
                let known = self.sources.contexts.iter().find(|c| c.context == name);
                match known.map(|c| c.unavailable.clone()) {
                    Some(Some(why)) => {
                        let name = self.context_name(&name);
                        self.errors[SOURCES] = Some(format!("{name} cannot be debugged: {why}."))
                    }
                    Some(None) => self.show_context(name, cx),
                    None => {}
                }
            }
            SourceOp::Symbols => self.ask_symbols(w, cx),
            SourceOp::UseSymbols(folder) => {
                // The folder of a release holds the one that is asked for.
                let inner = folder.join(".sk").join("symbols");
                let folder = if inner.is_dir() { inner } else { folder };
                self.debug("symbols", json!({"folder": folder}))
            }
            SourceOp::Go => {
                if self.sources.paused.is_some() {
                    self.stop_watches(&self.sources.context);
                    self.debug_pause("resume", json!({}));
                } else if !self.sources.requested {
                    self.need_debugger(cx);
                    self.sources.requested = true;
                    self.sources.refusal = None;
                    self.debug_here("pause", json!({}))
                }
            }
            SourceOp::Step(kind) => {
                if self.sources.paused.is_some() && !self.sources.stepping {
                    self.sources.stepping = true;
                    self.stop_watches(&self.sources.context);
                    self.debug_pause("step", json!({"kind": kind}))
                }
            }
            SourceOp::Frame(frame) => self.debug_pause("select", json!({"frame": frame})),
            SourceOp::Frames(first) => {
                self.sources.unfolded.insert(first);
            }
            SourceOp::Flip(path, object) => {
                if !self.sources.flipped.remove(&path) {
                    self.sources.flipped.insert(path);
                }
                if let Some(object) = object
                    && !self.sources.properties.contains_key(&object)
                {
                    self.debug_pause("properties", json!({"object": object}))
                }
            }
        }
    }
    /// An update may have moved the breakpoint while its box was open.
    pub fn prompted_line(&self, req: &Value) -> u32 {
        let mut all = self.sources.breakpoints.iter();
        let there = all.find(|b| req["id"] == b.id);
        there.map_or(req["line"].as_u64().unwrap_or(1) as u32, Breakpoint::shown)
    }
    /// The answer of the box [`SourceOp::Edit`] opens. An empty one makes it stop every time.
    pub fn edit_breakpoint(&mut self, req: &Value, text: &str, cx: &mut Context<Self>) {
        let line = self.prompted_line(req);
        let kind = match text.trim() {
            "" => Kind::Stop,
            text if req["log"] == true => Kind::Log(text.into()),
            text => Kind::When(text.into()),
        };
        self.replace(line, Some(kind), cx)
    }

    // -- what the app says ------------------------------------------------------------------------------

    pub fn debug_event(&mut self, event: Value, cx: &mut Context<Self>) {
        let Ok(event) = serde_json::from_value(event) else {
            return;
        };
        match event {
            proto::Event::State(state) => {
                let (context, paused) = (state.context.clone(), state.paused.clone());
                self.debug_state(state, cx);
                self.context_paused(&context, paused, cx)
            }
            proto::Event::Paused { context, paused } => {
                self.context_paused(&context, Some(paused), cx)
            }
            proto::Event::Resumed { context, pause } => {
                if self.paused_at(&context).is_some_and(|p| p.pause <= pause) {
                    self.context_paused(&context, None, cx)
                }
            }
            proto::Event::Breakpoint { breakpoint } => self.breakpoint_changed(breakpoint),
            proto::Event::Contexts { contexts } => self.contexts_changed(contexts, cx),
            proto::Event::Finished { context, finished } => {
                let mut asked = self.sources.interrupted.iter();
                let of = |req: &Value| {
                    let source = req["source"].as_str().filter(|source| !source.is_empty());
                    req["cmd"] == *finished.command && source.unwrap_or(MAIN) == context
                };
                if let Some(i) = asked.position(of) {
                    let request = self.sources.interrupted.remove(i);
                    let result = sk_devtools_client::reply(finished.reply);
                    self.event(Event::Reply { request, result }, cx)
                }
            }
        }
    }
    fn debug_state(&mut self, state: proto::State, cx: &mut Context<Self>) {
        for b in state.breakpoints {
            self.breakpoint_changed(b)
        }
        self.elements_changed(&state.dom_breakpoints);
        let v = &mut self.sources;
        if state.context == v.context {
            v.requested = state.requested;
            v.refusal = state.refused;
        } else {
            let other = v.elsewhere.entry(state.context).or_default();
            other.requested = state.requested;
            other.refusal = state.refused;
        }
        self.contexts_changed(state.contexts, cx)
    }
    fn contexts_changed(&mut self, contexts: Vec<proto::Context>, cx: &mut Context<Self>) {
        let v = &mut self.sources;
        v.contexts = contexts;
        let live = |name: &str| v.contexts.iter().any(|c| c.context == name);
        v.elsewhere.retain(|name, _| live(name));
        v.watches.asked.retain(|name, _| live(name));
        if !live(&v.context) {
            self.pause_over();
            self.show_context(MAIN.into(), cx)
        }
    }
    /// A context paused or went on. One that pauses comes on screen, unless another one is there that
    /// stands still.
    fn context_paused(
        &mut self,
        context: &str,
        paused: Option<proto::Paused>,
        cx: &mut Context<Self>,
    ) {
        let number = |paused: Option<&proto::Paused>| paused.map(|p| p.pause);
        if number(self.paused_at(context)) != number(paused.as_ref()) {
            self.sources.watches.asked.remove(context);
        }
        if context == self.sources.context {
            return match paused {
                Some(paused) => self.pause_began(paused, cx),
                None => self.pause_ended(cx),
            };
        }
        let other = self.sources.elsewhere.entry(context.into()).or_default();
        let was = std::mem::replace(&mut other.paused, paused);
        let other = other.clone();
        if let Some(paused) = other.paused {
            if self.paused().is_none() && was.is_none_or(|was| was.pause != paused.pause) {
                self.show_context(context.into(), cx)
            }
        } else if was.is_some() {
            self.went_on(context);
            self.settle()
        }
    }
    fn show_context(&mut self, context: String, cx: &mut Context<Self>) {
        let v = &mut self.sources;
        if context == v.context {
            return;
        }
        let now = v.elsewhere.remove(&context).unwrap_or_default();
        let ended = v.ended;
        let before = Elsewhere {
            requested: std::mem::replace(&mut v.requested, now.requested),
            refusal: std::mem::replace(&mut v.refusal, now.refusal),
            paused: v.paused.take().filter(|_| !ended),
        };
        let left = std::mem::replace(&mut v.context, context);
        v.elsewhere.insert(left.clone(), before);
        self.forget_pause();
        if ended {
            self.went_on(&left)
        }
        if let Some(paused) = now.paused {
            self.pause_began(paused, cx)
        }
    }
    fn breakpoint_changed(&mut self, now: proto::Breakpoint) {
        let of = |b: &&mut Breakpoint| {
            let set = b.set.as_ref();
            set.is_some_and(|set| set.breakpoint == now.breakpoint)
        };
        if let Some(b) = self.sources.breakpoints.iter_mut().find(of) {
            let moved = b.line != now.line;
            b.line = now.line;
            b.set = Some(now);
            if moved {
                self.save_app()
            }
        }
    }
    fn pause_began(&mut self, paused: proto::Paused, cx: &mut Context<Self>) {
        if self.paused().is_some_and(|p| p.pause == paused.pause) {
            return;
        }
        let v = &mut self.sources;
        v.paused = Some(paused);
        v.pauses += 1;
        v.stepping = false;
        v.ended = false;
        v.requested = false;
        v.refusal = None;
        v.unfolded.clear();
        self.debug_pause("stack", json!({}));
        self.show_frame(cx)
    }
    fn pause_ended(&mut self, cx: &mut Context<Self>) {
        if self.sources.paused.is_none() {
            return self.settle();
        }
        if !std::mem::take(&mut self.sources.stepping) {
            self.pause_over();
            return self.show_next_pause(cx);
        }
        self.sources.ended = true;
        let pauses = self.sources.pauses;
        cx.spawn(async move |v, cx| {
            cx.background_executor().timer(STEP_GRACE).await;
            let _ = v.update(cx, |v, cx| {
                if v.sources.pauses == pauses {
                    v.pause_over();
                    v.show_next_pause(cx);
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn pause_over(&mut self) {
        let was = self.sources.paused.take().is_some();
        self.forget_pause();
        if was {
            let context = self.sources.context.clone();
            self.went_on(&context);
            self.settle()
        }
    }
    /// Shows another context that stands still, now that this one does not.
    fn show_next_pause(&mut self, cx: &mut Context<Self>) {
        let v = &self.sources;
        let paused = |name: &&String| v.elsewhere[*name].paused.is_some();
        let mut waiting: Vec<_> = v.elsewhere.keys().filter(paused).cloned().collect();
        waiting.sort();
        if v.paused.is_none()
            && let Some(next) = waiting.into_iter().next()
        {
            self.show_context(next, cx)
        }
    }
    fn forget_pause(&mut self) {
        let v = &mut self.sources;
        v.pauses += 1;
        v.stepping = false;
        v.ended = false;
        v.stack = None;
        v.scopes = None;
        v.properties.clear();
        v.watches.pause_over();
        self.mark_lines()
    }
    /// The window answers again what it refused while it stood still.
    fn went_on(&mut self, context: &str) {
        if context == MAIN && std::mem::take(&mut self.sources.refused) {
            self.load_panel();
            self.details()
        }
    }
    /// Takes a reply that a pause withheld. `Some` is one to go on with, and `true` in it means that its
    /// error is no fault to show.
    pub fn withheld(
        &mut self,
        request: &Value,
        result: Result<Value, Failure>,
    ) -> Option<(Result<Value, Failure>, bool)> {
        match result {
            Err(e) if e.paused && e.pending => {
                self.sources.interrupted.push(request.clone());
                None
            }
            Err(mut e) if e.paused && request["cmd"] != FEATURE => {
                self.sources.refused = true;
                // Else a panel would replace what it shows with this message.
                e.unavailable = request["cmd"] == "heap";
                Some((Err(e), true))
            }
            result => Some((result, false)),
        }
    }
    pub fn debug_reply(
        &mut self,
        req: &Value,
        result: Result<Value, Failure>,
        cx: &mut Context<Self>,
    ) {
        let op = req["op"].as_str().unwrap_or_default();
        if op == "eval" {
            return self.watch_reply(req, result);
        }
        if op == "break" && req["on"].is_string() {
            return self.element_reply(req, result);
        }
        let of_pause = ["stack", "select", "scopes", "properties"].contains(&op);
        // Every context counts its pauses from 1.
        if of_pause && req["context"] != *self.sources.context {
            return;
        }
        let data = match result {
            Ok(data) => data,
            Err(e) => {
                match op {
                    "break" => {
                        let mut all = self.sources.breakpoints.iter_mut();
                        if let Some(b) = all.find(|b| req["local"] == b.id) {
                            b.failed = Some(sentence(&e.message))
                        }
                    }
                    "source" => {
                        if self.is_open(req) {
                            self.read_disk(cx)
                        }
                    }
                    "step" | "resume" => self.sources.stepping = false,
                    // Of a pause that is over.
                    "stack" | "select" | "scopes" | "properties" => {}
                    _ => self.errors[SOURCES] = Some(sentence(&e.message)),
                }
                return;
            }
        };
        fn read<T: serde::de::DeserializeOwned>(data: Value) -> Option<T> {
            serde_json::from_value(data).ok()
        }
        let now = self.paused().map(|p| p.pause);
        match op {
            "break" => {
                let Some(set) = read::<proto::Breakpoint>(data) else {
                    return;
                };
                let mut all = self.sources.breakpoints.iter_mut();
                match all.find(|b| req["local"] == b.id) {
                    Some(b) => {
                        b.failed = None;
                        b.line = set.line;
                        b.set = Some(set);
                    }
                    None => self.debug("unbreak", json!({"breakpoint": set.breakpoint})),
                }
            }
            "stack" | "select" => {
                let stack = read::<proto::Stack>(data).filter(|s| Some(s.pause) == now);
                if let Some(stack) = stack {
                    self.sources.stack = Some(stack);
                    self.read_frame(cx);
                    self.show_frame(cx)
                }
            }
            "scopes" => {
                if let Some(scopes) = read::<proto::Scopes>(data).filter(|s| Some(s.pause) == now) {
                    self.sources.properties.clear();
                    self.sources.scopes = Some(scopes);
                    self.load_values()
                }
            }
            "properties" => {
                if req["pause"].as_u64() == now
                    && let Some(found) = read::<proto::Properties>(data)
                {
                    self.sources.properties.insert(found.object.clone(), found);
                    self.load_values()
                }
            }
            "scripts" => {
                if let Some(found) = read::<proto::Scripts>(data) {
                    self.sources.scripts = found.scripts;
                    self.sources.worker_files = found.worker_files;
                    self.sources.scripts.retain(|s| !s.internal);
                    self.open_main(cx);
                }
            }
            "source" => {
                if self.is_open(req)
                    && let Some(source) = read::<proto::Source>(data)
                    && let Some(open) = &mut self.sources.open
                {
                    open.running = true;
                    open.path = source.file.or(open.path.take());
                    open.outdated = source.outdated;
                    open.unmapped = source.unmapped;
                    self.show_text(&source.text)
                }
            }
            "stop" => {}
            "symbols" => {
                self.errors[SOURCES] = None;
                self.sources.open = None;
                self.debug("scripts", json!({}));
                if self.sources.paused.is_some() {
                    self.debug_pause("stack", json!({}))
                }
            }
            _ => {
                if let Some(state) = read(data) {
                    self.debug_state(state, cx)
                }
            }
        }
    }
    /// Asks for what the selected call has. What a person evaluated may have changed it.
    pub fn read_frame(&mut self, cx: &mut Context<Self>) {
        if let Some(frame) = self.selected_frame().map(|f| f.frame) {
            self.debug_pause("scopes", json!({"frame": frame}));
            self.ask_watches(None, cx)
        }
    }
    /// Asks for the properties of values that were open at the last pause, or are now.
    fn load_values(&mut self) {
        for (path, object) in self.open_objects() {
            if !self.sources.properties.contains_key(&object) && !path.is_empty() {
                self.debug_pause("properties", json!({"object": object}))
            }
        }
    }

    // -- files ---------------------------------------------------------------------------------------------

    /// What the file list shows: the app's modules, or its scripts if there is no builder to tell them.
    fn files(&self) -> Vec<File> {
        let v = &self.sources;
        let known = v.modules.iter().chain(&v.worker_files);
        let mut files: Vec<File> = known.map(|id| File::module(id)).collect();
        for script in &v.scripts {
            match &script.module {
                Some(id) if v.modules.contains(id) => {}
                Some(id) if v.root.join(id).is_file() => files.push(File::module(id)),
                Some(_) => {}
                None if !script.files.is_empty() => {
                    files.extend(script.files.iter().map(|path| File::module(path)))
                }
                None if v.modules.is_empty() => files.push(File {
                    url: script.url.clone(),
                    script: Some((MAIN.into(), script.script)),
                }),
                None => {}
            }
        }
        files.sort_by(|a, b| a.url.cmp(&b.url));
        files.dedup_by(|a, b| a.url == b.url);
        files
    }
    /// Files with `needle` in their path, those with it in their name first.
    pub fn found_files(&self, needle: &str) -> Vec<(String, File)> {
        let needle = needle.trim().to_lowercase();
        let files = self.files();
        let common = common_folder(files.iter().map(|f| &*f.url)).len();
        let mut found: Vec<_> = files
            .into_iter()
            .map(|file| (file.url[common..].to_owned(), file))
            .filter(|(label, _)| label.to_lowercase().contains(&needle))
            .collect();
        found.sort_by_key(|(label, _)| {
            let name = label.rsplit('/').next().unwrap_or(label).to_lowercase();
            (!name.starts_with(&needle), !name.contains(&needle))
        });
        found
    }
    pub fn load_sources(&mut self, cx: &mut Context<Self>) {
        if self.sources.on && self.debugs() {
            self.debug("scripts", json!({}))
        }
        if !self.open_main(cx) {
            self.load_open(cx)
        }
    }
    /// Opens the file that tells the most, if none is open.
    fn open_main(&mut self, cx: &mut Context<Self>) -> bool {
        if self.panel != SOURCES || self.sources.open.is_some() || self.paused().is_some() {
            return false;
        }
        // The root component tells more than the first file by name.
        let files = self.files();
        let main = |f: &&File| {
            let name = f.url.rsplit('/').next().unwrap_or_default();
            name.starts_with("App.")
        };
        let Some(file) = files.iter().find(main).or(files.first()) else {
            return false;
        };
        self.open_file(file.clone(), None, cx);
        true
    }
    /// The open file is code of a packaged app whose source map the app did not find.
    fn lacks_symbols(&self) -> bool {
        let v = &self.sources;
        let unmapped = v.open.as_ref().is_some_and(|open| open.unmapped.is_some());
        unmapped && v.modules.is_empty() && self.debugs()
    }
    fn ask_symbols(&mut self, w: &Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use this folder".into()),
        });
        cx.spawn_in(w, async move |view, cx| {
            let Ok(answer) = asked.await else { return };
            let _ = view.update_in(cx, |v, w, cx| match answer {
                Ok(paths) => {
                    if let Some(path) = paths.and_then(|p| p.into_iter().next()) {
                        v.act(Action::Debug(SourceOp::UseSymbols(path)), w, cx)
                    }
                }
                Err(e) => {
                    v.errors[SOURCES] = Some(sentence(&e.to_string()));
                    cx.notify()
                }
            });
        })
        .detach()
    }
    fn open_file(&mut self, file: File, line: Option<u32>, cx: &mut Context<Self>) {
        let v = &mut self.sources;
        if let Some(open) = v.open.as_mut().filter(|o| o.file == file) {
            open.reveal = line.or(open.reveal);
            open.found = None;
            let current = file.script.is_some() || open.context == v.context;
            if current && matches!(open.loaded, Some(Ok(()))) {
                self.mark_lines();
                return;
            }
        } else {
            self.sources.open = Some(Open {
                path: None,
                loaded: None,
                running: false,
                outdated: false,
                unmapped: None,
                lines: 0,
                cut: false,
                reveal: line,
                found: None,
                modified: None,
                context: String::new(),
                file,
            });
            self.sources.hover = None;
        }
        self.load_open(cx)
    }
    /// Opens a file at a line and marks it.
    fn find_line(&mut self, file: File, line: Option<u32>, cx: &mut Context<Self>) {
        self.open_file(file, line, cx);
        if let Some(open) = &mut self.sources.open {
            open.found = line
        }
        self.mark_lines()
    }
    fn file_of(&self, place: &proto::Place) -> File {
        // What a worker runs is one script made of many files.
        let bundled = || self.file_at(place.file.as_deref()?);
        match &place.module {
            Some(id) => File::module(id),
            None => bundled().unwrap_or_else(|| File {
                url: place.url.clone(),
                script: Some((place.context.clone().unwrap_or(MAIN.into()), place.script)),
            }),
        }
    }
    /// The file at a path on this disk, if it is one of the app's or of a package beside it.
    fn file_at(&self, path: &str) -> Option<File> {
        let same = |a: &str, b: &str| {
            if cfg!(windows) {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        };
        let path = path.replace('\\', "/");
        let mut packaged = self.sources.scripts.iter().flat_map(|s| &s.files);
        if let Some(file) = packaged.find(|file| same(file, &path)) {
            return Some(File::module(file));
        }
        let root = self.sources.root.to_str()?.replace('\\', "/");
        let root = root.trim_end_matches('/');
        let (dir, id) = path.split_at_checked(root.len())?;
        let id = id
            .strip_prefix('/')
            .filter(|_| !root.is_empty() && same(dir, root))?;
        let own = self.sources.modules.iter().find(|own| same(own, id));
        match own {
            Some(own) => Some(File::module(own)),
            None => self
                .sources
                .root
                .join(id)
                .is_file()
                .then(|| File::module(id)),
        }
    }
    /// Follows a link: to the file here, or with Ctrl held to a person's own editor.
    pub fn show_place(
        &mut self,
        place: sk_devtools_proto::console::Place,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.file_at(&place.file) {
            Some(file) if !w.modifiers().secondary(cx) => {
                self.source_op(SourceOp::Open(file, Some(place.line)), w, cx)
            }
            _ => self.log_op(LogOp::Open(place), cx),
        }
    }
    fn is_open(&self, req: &Value) -> bool {
        let open = self.sources.open.as_ref();
        open.is_some_and(|open| {
            let script = open.file.script.as_ref();
            req["for"] == *open.file.url
                && req["context"] == *open.context
                && req["script"].as_u64() == script.map(|(_, script)| u64::from(*script))
        })
    }
    /// From the app while the debugger is on, since that is the version it runs; else from the disk.
    fn load_open(&mut self, cx: &mut Context<Self>) {
        let v = &mut self.sources;
        let Some(open) = &mut v.open else {
            return;
        };
        let script = open.file.script.as_ref();
        open.context = script.map_or(&v.context, |(context, _)| context).clone();
        let mut request = json!({"for": open.file.url, "context": open.context});
        match script {
            Some((_, script)) => request["script"] = (*script).into(),
            None => request["url"] = (*open.file.url).into(),
        }
        if !self.sources.on || !self.debugs() || self.offline.is_some() {
            return self.read_disk(cx);
        }
        self.debug("source", request)
    }
    fn read_disk(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.sources.open else {
            return;
        };
        let file = open.file.clone();
        let path = self.sources.root.join(&file.url);
        let read: Task<Option<(String, Option<SystemTime>)>> =
            cx.background_executor().spawn(async move {
                let text = file.script.is_none().then(|| std::fs::read(&path));
                let text = String::from_utf8(text?.ok()?).ok()?;
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
                Some((text, modified(&path)))
            });
        let file = open.file.clone();
        cx.spawn(async move |v, cx| {
            let read = read.await;
            let _ = v.update(cx, |v, cx| {
                let path = v.sources.root.join(&file.url);
                let Some(open) = v.sources.open.as_mut().filter(|o| o.file == file) else {
                    return;
                };
                match read {
                    Some((text, modified)) => {
                        open.running = false;
                        open.outdated = false;
                        open.unmapped = None;
                        open.path = Some(path.to_string_lossy().into_owned());
                        open.modified = modified;
                        v.show_text(&text)
                    }
                    // What is on screen stays: the file is gone, not what it said.
                    None if matches!(open.loaded, Some(Ok(()))) => {}
                    None => {
                        open.loaded = Some(Err(
                            "The app has not loaded this file, and it is not on this disk.".into(),
                        ))
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn show_text(&mut self, text: &str) {
        let Some(open) = &mut self.sources.open else {
            return;
        };
        let (text, was_cut) = cut(text);
        open.cut = was_cut;
        open.lines = text.split('\n').count() as u32;
        let fresh = !matches!(open.loaded, Some(Ok(())));
        open.loaded = Some(Ok(()));
        let mut core = self.code_text.core.borrow_mut();
        if fresh || core.doc().text() != text {
            // The lines a file had say nothing about the next one.
            core.set_line_decorations("pause", vec![]);
            core.set_decorations("syntax", vec![]);
            core.set_value(EditorValue::plain(&text));
            if fresh {
                core.set_selection(sk_editor::Selection::caret(0));
            }
            if text.len() <= LARGEST_COLOURED {
                core.set_decorations("syntax", highlight::highlight(&open.file.url, &text));
            }
            if !fresh {
                open.found = None
            }
            self.sources.drawn = None;
        }
        drop(core);
        self.mark_lines()
    }
    fn show_frame(&mut self, cx: &mut Context<Self>) {
        self.sources.held = self.breakpoint_prompt().is_some();
        if self.sources.held {
            return self.mark_lines();
        }
        let paused = self.paused().and_then(|p| p.place.clone());
        let selected = self.selected_frame().map(|frame| frame.place.clone());
        if let Some(place) = selected.unwrap_or(paused) {
            self.open_file(self.file_of(&place), Some(place.line), cx)
        }
        self.mark_lines()
    }
    /// The line the app is paused in, or the one a caller waits in, and the one a link led to.
    fn mark_lines(&mut self) {
        let frame = self.selected_frame().cloned();
        let of = |place: &proto::Place| (self.file_of(place), place.line);
        let place = match (&self.sources.paused, &frame) {
            (None, _) => None,
            (_, Some(frame)) => frame.place.as_ref().map(of),
            (Some(paused), None) => paused.place.as_ref().map(of),
        };
        let v = &mut self.sources;
        let top = v.stack.as_ref().and_then(|s| s.frames.first());
        let is_top = frame.is_none() || frame.as_ref().map(|f| f.frame) == top.map(|f| f.frame);
        let open = v.open.as_ref();
        let place = place.filter(|(file, _)| open.is_some_and(|open| open.file == *file));
        let mark = place.map(|(_, line)| (line, is_top));
        v.marked = mark;
        let Some(open) = open.filter(|open| matches!(open.loaded, Some(Ok(())))) else {
            return;
        };
        let found = open
            .found
            .filter(|line| mark.is_none_or(|(at, _)| at != *line));
        if v.drawn == Some((mark, found)) {
            return;
        }
        let fresh = v.drawn.is_none_or(|(_, last)| last != found);
        v.drawn = Some((mark, found));
        let line = |line: u32, name: &str| LineDecoration {
            line: line.saturating_sub(1) as usize,
            name: name.into(),
            gutter: None,
        };
        let mark = mark.map(|(at, top)| line(at, if top { "paused" } else { "waits" }));
        let shown = found.map(|at| line(at, "found"));
        let mut core = self.code_text.core.borrow_mut();
        core.set_line_decorations("pause", mark.into_iter().chain(shown).collect());
        // Where F9 and a selection with the keyboard go on from.
        if let Some(at) = found.filter(|at| fresh && *at <= open.lines) {
            let start = core.doc().line_range(at.saturating_sub(1) as usize).start;
            core.set_selection(sk_editor::Selection::caret(start));
        }
    }

    // -- edits while the panel is open -----------------------------------------------------------------------

    /// Looks for a new build and for edits of the open file while the panel is on screen.
    fn watch_files(&mut self, cx: &mut Context<Self>) {
        if self.sources.watching {
            return;
        }
        self.sources.watching = true;
        cx.spawn(async move |v, cx| loop {
            cx.background_executor().timer(TICK).await;
            let asked = v.update(cx, |v, _| {
                v.sources.watching = v.panel == SOURCES && v.offline.is_none();
                let open = v.sources.open.as_ref().and_then(|open| open.path.clone());
                let manifest = v.client.slot().join("manifest.json");
                v.sources.watching.then_some((manifest, open))
            });
            let Ok(Some((manifest, open))) = asked else {
                break;
            };
            let looks = cx.background_executor().spawn(async move {
                (
                    modified(&manifest),
                    open.and_then(|path| modified(Path::new(&path))),
                )
            });
            let (manifest, open) = looks.await;
            if v.update(cx, |v, cx| v.files_seen(manifest, open, cx))
                .is_err()
            {
                break;
            }
        })
        .detach();
    }
    fn files_seen(
        &mut self,
        manifest: Option<SystemTime>,
        file: Option<SystemTime>,
        cx: &mut Context<Self>,
    ) {
        let built = self.sources.manifest != manifest;
        if built {
            self.sources.manifest = manifest;
            (_, self.sources.root, self.sources.modules) = app_of(self.client.slot());
            if self.sources.on && self.debugs() {
                self.debug("scripts", json!({}))
            }
            cx.notify()
        }
        let paused = self.sources.paused.is_some();
        let Some(open) = &mut self.sources.open else {
            return;
        };
        let edited = open.modified != file;
        open.modified = file;
        // The app takes a build a moment after it was written, and a paused one after the pause.
        if built || edited || (open.running && open.outdated && !paused) {
            self.load_open(cx)
        }
    }

    // -- for tests and agents ---------------------------------------------------------------------------------

    pub fn source_action(&self, req: &Value) -> Result<SourceOp, String> {
        let line = || req["line"].as_u64().map(|n| n as u32);
        let at_line = || line().ok_or("Pass a line");
        let named = |key: &str| req[key].as_str().ok_or(format!("Pass a {key}"));
        Ok(match req["op"].as_str().unwrap_or_default() {
            "open" => SourceOp::Open(File::module(named("file")?), line()),
            "toggle" => SourceOp::Toggle(at_line()?),
            "menu" => SourceOp::LineMenu(at_line()?),
            "edit" => SourceOp::Edit(at_line()?, req["log"] == true),
            "turn" => {
                let i = self
                    .breakpoint_at(at_line()?)
                    .ok_or("No breakpoint there")?;
                let b = &self.sources.breakpoints[i];
                SourceOp::Turn(b.id, !b.on)
            }
            "frame" => SourceOp::Frame(req["frame"].as_u64().ok_or("Pass a frame")? as u32),
            "flip" => {
                let path = named("path")?;
                let row = self.all_values().into_iter().find(|row| row.path == path);
                SourceOp::Flip(path.into(), row.and_then(|row| row.object))
            }
            "exceptions" => {
                let mode = named("mode")?;
                let mut all = Exceptions::ALL.into_iter();
                let found = all.find(|(_, name, _)| *name == mode);
                SourceOp::Exceptions(found.ok_or("Unknown mode")?.0)
            }
            "debugger" => SourceOp::Debugger(req["on"] == true),
            "context" => SourceOp::Context(named("name")?.into()),
            "symbols" => SourceOp::UseSymbols(named("folder")?.into()),
            "section" => {
                let mut all = view::SECTIONS.into_iter();
                let name = named("name")?;
                SourceOp::Section(all.find(|s| *s == name).ok_or("Unknown section")?)
            }
            "watch" | "unwatch" => {
                let found = req["expression"].as_str().map(|text| {
                    let mut all = self.sources.watches.list.iter();
                    all.find(|w| w.text == text)
                        .map(|w| w.id)
                        .ok_or("No such watch")
                });
                match found.transpose()? {
                    Some(id) if req["op"] == "unwatch" => SourceOp::Unwatch(id),
                    id => SourceOp::Watch(id),
                }
            }
            op => return Err(format!("Unknown sources op {op}")),
        })
    }
    pub fn sources_state(&self) -> Value {
        let v = &self.sources;
        let at = |place: &Option<proto::Place>| {
            let place = place.as_ref()?;
            Some(json!({"file": self.file_of(place).url, "line": place.line}))
        };
        json!({
            "available": self.debugs(), "on": v.on, "exceptions": v.exceptions.names().0,
            "files": self.files().into_iter().map(|f| f.url).collect::<Vec<_>>(),
            "open": v.open.as_ref().map(|o| json!({
                "file": o.file.url, "path": o.path, "lines": o.lines, "running": o.running,
                "outdated": o.outdated, "shown": matches!(o.loaded, Some(Ok(()))),
            })),
            "lacksSymbols": self.lacks_symbols(), "error": self.errors[SOURCES],
            "context": v.context,
            "contexts": v.contexts.iter().map(|c| json!({
                "context": c.context, "name": self.context_name(&c.context),
                "paused": self.paused_at(&c.context).is_some(), "unavailable": c.unavailable,
            })).collect::<Vec<_>>(),
            "marked": v.marked.map(|(line, _)| line),
            "found": v.open.as_ref().and_then(|o| o.found),
            "folded": v.folded,
            "watches": v.watches.list.iter().map(|w| json!({
                "expression": w.text,
                "error": w.value.as_ref().and_then(|v| v.as_ref().err()),
                "values": self.watch_rows(w).into_iter().map(|row| json!({
                    "path": row.path, "name": row.name, "text": row.text, "object": row.object,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "breakpoints": v.breakpoints.iter().map(|b| {
                let mut one = to_json(std::slice::from_ref(b))[0].take();
                one["shown"] = b.shown().into();
                one["set"] = b.set.as_ref().is_some_and(|s| !s.places.is_empty()).into();
                one["problem"] = b.problem().into();
                one
            }).collect::<Vec<_>>(),
            "elements": v.elements.iter().map(|stop| json!({
                "node": stop.node, "on": stop.on, "label": stop.label, "active": stop.active,
                "selector": stop.selector,
                "set": stop.set.is_some(), "problem": stop.problem,
            })).collect::<Vec<_>>(),
            "unavailable": self.why_no_debugger(), "refusal": v.refusal,
            "paused": v.paused.as_ref().map(|p| json!({
                "pause": p.pause, "reason": p.reason, "function": p.function, "at": at(&p.place),
            })),
            "frames": v.stack.iter().flat_map(|s| &s.frames).map(|f| json!({
                "frame": f.frame, "function": f.function, "at": at(&f.place), "internal": f.internal,
            })).collect::<Vec<_>>(),
            "selected": v.stack.as_ref().map(|s| s.selected),
            "awaiting": v.stack.iter().flat_map(|s| &s.awaiting).map(|f| json!({
                "function": f.function, "at": at(&f.place),
            })).collect::<Vec<_>>(),
            "values": self.values().into_iter().map(|row| json!({
                "path": row.path, "name": row.name, "text": row.text, "object": row.object,
            })).collect::<Vec<_>>(),
        })
    }
}

fn named(function: &str) -> String {
    if function.is_empty() {
        "(anonymous)".into()
    } else {
        function.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_come_back_as_they_were_saved() {
        let saved = json!([
            {"url": "src/a.ts", "line": 3, "on": true},
            {"url": "src/a.ts", "line": 9, "on": false, "condition": "n > 3"},
            {"url": "src/b.vue", "line": 1, "on": true, "log": "'n', n"},
        ]);
        let read = from_json(&saved);
        assert_eq!(read[1].kind, Kind::When("n > 3".into()));
        assert_eq!(to_json(&read), saved);
        assert!(from_json(&json!([{"line": 3}, {"url": "a", "line": 0}, 7])).is_empty());
    }

    #[test]
    fn files_share_the_folder_they_are_all_in() {
        let of = |paths: &[&'static str]| common_folder(paths.iter().copied());
        assert_eq!(of(&["app/src/a.ts", "app/src/lib/b.ts"]), "app/src/");
        assert_eq!(of(&["app/src/a.ts", "app/srcs/b.ts"]), "app/");
        assert_eq!(of(&["a.ts", "src/b.ts"]), "");
        assert_eq!(of(&["src/a.ts"]), "src/");
        assert_eq!(of(&[]), "");
    }

    #[test]
    fn a_line_too_long_to_draw_is_cut_between_characters() {
        let long = "é".repeat(LONGEST_LINE);
        let (text, was_cut) = cut(&format!("a\r\n{long}\nb"));
        let lines: Vec<_> = text.split('\n').collect();
        assert!(was_cut && lines[1].len() <= LONGEST_LINE);
        assert_eq!((lines[0], lines[2]), ("a", "b"));
    }
}
