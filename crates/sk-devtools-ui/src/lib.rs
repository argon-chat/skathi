mod actions;
mod application;
mod components;
mod control;
mod editing;
mod heap;
mod icons;
mod issues;
mod logs;
mod memory;
mod model;
mod network;
mod panels;
mod performance;
mod recording;
mod settings;
mod sources;
#[cfg(all(test, windows))]
mod tests;
mod theme;
mod timeline;
mod tools;
use tools::*;
mod traffic;
mod widgets;

use accesskit::Role;
use actions::{Action, Setting};
#[cfg(windows)]
use gpui::WindowBackgroundAppearance;
use gpui::{
    div, font, point, prelude::*, px, relative, rgb, size, App, Bounds, ClipboardItem, Context,
    CursorStyle, Div, Entity, FocusHandle, Focusable, FontStyle, FontWeight, HighlightStyle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, QuitMode, Rgba,
    ScrollHandle, SharedString, Stateful, StyledText, TitlebarOptions, Window, WindowAppearance,
    WindowBounds, WindowControlArea, WindowOptions,
};
use icons::{icon, Icon};
use logs::LogOp;
use serde_json::{json, Value};
use sk_devtools_client::{find, Client, Event, Model, Target, Update, INITIAL_DEPTH, MAX_DEPTH};
use sk_devtools_proto::reply::{Completion, LogEntry, Rules, Styles, Tree};
use sk_elements::{
    editor::{EditorShared, EditorState},
    TextInputState,
};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};
use theme::Theme;
use traffic::NetOp;
use widgets::*;

const TITLE: &str = "Skathi devtools";
const PANELS: &[&str] = &[
    "Elements",
    "Console",
    "Network",
    "Performance",
    "Memory",
    "Application",
    "Components",
    "Issues",
    "Sources",
];
const SIDES: &[&str] = &["Styles", "Computed", "Box model", "Listeners"];
const COMMANDS: &[(&str, Action)] = &[
    ("Light theme", Action::Pin(Some(false))),
    ("Dark theme", Action::Pin(Some(true))),
    ("System theme", Action::Pin(None)),
    ("Pick element", Action::Pick),
    ("Toggle console", Action::Drawer),
    ("Clear console", Action::Clear),
    ("Show timestamps", Action::Setting(Setting::Timestamps)),
    ("Preserve log", Action::Setting(Setting::PreserveLog)),
    (
        "Export HAR",
        Action::Net(NetOp::Export { sensitive: false }),
    ),
    ("Import HAR", Action::Net(NetOp::Import)),
    ("Search", Action::Search),
    ("Open file", Action::Menu(Menu::Files)),
    ("Refresh", Action::Refresh),
    ("Add declaration", Action::Edit(String::new())),
    ("Reconnect", Action::Reconnect),
    ("Switch window", Action::Menu(Menu::Windows)),
    ("Settings", Action::Settings(true)),
    ("Show internal nodes", Action::Setting(Setting::Internal)),
    ("Keep the app awake", Action::Setting(Setting::Awake)),
    ("Toggle paint flashing", Action::Overlay("paint")),
    ("Toggle layout shift regions", Action::Overlay("shifts")),
    ("Toggle layer borders", Action::Overlay("layers")),
    ("Toggle hit-test boxes", Action::Overlay("hits")),
    ("Toggle frame meter", Action::Overlay("meter")),
    ("Clear site data", Action::ClearSiteData),
    ("Undo edit", Action::Editing(editing::EditOp::Undo)),
    (
        "Force element state",
        Action::Editing(editing::EditOp::Bar(false)),
    ),
    (
        "Toggle classes",
        Action::Editing(editing::EditOp::Bar(true)),
    ),
    ("Heap snapshots", Action::Heap(heap::HeapOp::Show(true))),
    ("Open recording", Action::Rec(recording::RecOp::Open)),
    ("Pinia stores", Action::Comp(components::CompOp::View(true))),
];

fn command(name: &str) -> Option<Action> {
    PANELS
        .iter()
        .position(|p| p.eq_ignore_ascii_case(name))
        .map(Action::Panel)
        .or_else(|| {
            COMMANDS
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, a)| a.clone())
        })
}

#[derive(Clone, Copy)]
pub struct Hooks {
    pub mark: fn(&'static str),
    pub timing: fn() -> Option<BTreeMap<String, f64>>,
    pub contrast: fn() -> bool,
    pub prepare: fn(&mut Window) -> isize,
    pub paint: fn(isize),
    pub shown: fn(isize),
}
impl Default for Hooks {
    fn default() -> Self {
        Self {
            mark: |_| {},
            timing: || None,
            contrast: || false,
            prepare: |_| 0,
            paint: |_| {},
            shown: |_| {},
        }
    }
}

/// What the inspector starts with. Without a `target` it is only a viewer for recordings.
pub struct Launch {
    pub target: Option<PathBuf>,
    pub recording: Option<PathBuf>,
    pub slot: PathBuf,
    pub window: Option<u64>,
    pub hooks: Hooks,
}

pub fn run(launch: Launch) {
    let Launch {
        target,
        recording,
        slot,
        window,
        hooks,
    } = launch;
    let standalone = target.is_none();
    let (client, events) = target.map_or_else(Client::detached, Client::connect);
    let calls = control::listen(slot.clone())
        .map_err(|e| eprintln!("Cannot start inspector controls: {e}"))
        .ok();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            sk_elements::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1080.), px(720.)),
                    cx,
                ))),
                window_min_size: Some(size(px(480.), px(320.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(TITLE.into()),
                    appears_transparent: true,
                    traffic_light_position: cfg!(target_os = "macos")
                        .then_some(point(px(13.), px(11.))),
                }),
                #[cfg(windows)]
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                #[cfg(target_os = "linux")]
                window_decorations: Some(gpui::WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                app_id: Some("land.skathi.devtools".into()),
                app_owns_titlebar_drag: true,
                show: cfg!(target_os = "linux"),
                focus: false,
                ..Default::default()
            };
            let open = cx.open_window(options, move |w, cx| {
                (hooks.mark)("windowCreated");
                let entity = cx.new(|cx| {
                    let mut v = Inspector::new(client, window, slot, hooks, w, cx);
                    v.standalone = standalone;
                    if standalone || recording.is_some() {
                        v.panel = 3;
                        v.timeline.live = false;
                    }
                    if let Some(path) = recording {
                        v.rec_op(recording::RecOp::Load(path), cx);
                    }
                    v
                });
                let view = entity.downgrade();
                w.spawn(cx, async move |cx| {
                    while let Ok(event) = events.recv().await {
                        if view
                            .update_in(cx, |v, _, cx| {
                                v.event(event, cx);
                                for event in std::iter::from_fn(|| events.try_recv().ok()).take(63)
                                {
                                    v.event(event, cx)
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                if let Some(rx) = calls {
                    let view = entity.downgrade();
                    w.spawn(cx, async move |cx| {
                        while let Ok(call) = rx.recv().await {
                            let Ok(result) =
                                view.update_in(cx, |v, w, cx| v.control(call.request, w, cx))
                            else {
                                break;
                            };
                            let _ = call.reply.send(result);
                        }
                    })
                    .detach();
                }
                (hooks.mark)("codeReady");
                entity
            });
            cx.spawn(async move |cx| {
                let handle = match open.await {
                    Ok(handle) => handle,
                    Err(e) => {
                        eprintln!("Cannot open inspector: {e}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };
                if let Ok(raw) = cx.update(|cx| handle.update(cx, |_, w, _| (hooks.prepare)(w))) {
                    (hooks.paint)(raw);
                    let _ = cx.update(|cx| {
                        handle.update(cx, |_, w, _| {
                            w.show_window(
                                false,
                                || true,
                                move |ok| {
                                    if ok {
                                        (hooks.shown)(raw)
                                    }
                                },
                            )
                        })
                    });
                }
            })
            .detach();
        });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Menu {
    Palette,
    Windows,
    Context,
    Levels,
    Sources,
    /// The app's files, by name.
    Files,
    Completion,
    Actions,
    Declaration,
    Value,
    /// Asks before what `tools.confirm` holds is sent.
    Confirm,
}

struct Inspector {
    client: Client,
    model: Model,
    version: u64,
    target: Target,
    slot: PathBuf,
    hooks: Hooks,
    frames: u64,
    painted: bool,
    window: Option<u64>,
    /// No app to connect to.
    standalone: bool,
    offline: Option<String>,
    disabled: bool,
    errors: [Option<String>; PANELS.len()],
    tools: Tools,
    panel: usize,
    side: usize,
    drawer: bool,
    split: f32,
    drag: bool,
    theme: Theme,
    pin: Option<bool>,
    settings: settings::Settings,
    settings_open: bool,
    contrast: bool,
    focus: FocusHandle,
    menu: Option<Menu>,
    cursor: usize,
    search: bool,
    field: Entity<TextInputState>,
    style_field: Entity<TextInputState>,
    comp_field: Entity<TextInputState>,
    watch_field: Entity<TextInputState>,
    style_needle: String,
    comps: components::ComponentsView,
    issues: issues::IssuesView,
    edit: editing::EditState,
    mouse: (f32, f32),
    anchor: (f32, f32),
    editor_focused: bool,
    timeline: timeline::Timeline,
    recordings: recording::Recordings,
    menu_items: Vec<(String, Action)>,
    memory: memory::MemoryView,
    heap: heap::HeapView,
    writes: u32,
    editor: Entity<EditorState>,
    shared: std::rc::Rc<EditorShared>,
    sources: sources::SourcesView,
    /// The code the Sources panel shows.
    code: Entity<EditorState>,
    code_text: std::rc::Rc<EditorShared>,
    history: Vec<String>,
    history_at: usize,
    draft: String,
    completing: bool,
    _keys: gpui::Subscription,
    completion: Option<Completion>,
    level: String,
    source: String,
    filter: String,
    selection: Selection,
    folds: HashSet<u32>,
    objects: HashSet<String>,
    logs: logs::LogsView,
    traffic: traffic::Traffic,
    local_seq: u64,
    scrolls: Scrolls,
    texts: std::rc::Rc<std::cell::RefCell<TextSelection>>,
    expanded: HashSet<u32>,
    depth: usize,
    selected: Option<u32>,
    pending: Option<u32>,
    picking: bool,
    styles: Option<Styles>,
    rules: Option<Rules>,
    matches: Vec<u32>,
    needle: String,
    query_hits: Vec<u32>,
}
impl Inspector {
    fn new(
        client: Client,
        window: Option<u64>,
        slot: PathBuf,
        hooks: Hooks,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(windows)]
        cx.observe_window_activation(w, |_, _, cx| cx.notify())
            .detach();
        cx.observe_window_appearance(w, |_, _, cx| cx.notify())
            .detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let shared = EditorShared::new();
        let code_text = EditorShared::new();
        // The editor's own keystroke interceptor and key bindings run before any capture
        // listener, so Enter, history and completion keys are claimed here first.
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, w, cx| {
            let Some(event) = &event.key_down else {
                return;
            };
            let _ = weak.update(cx, |v, cx| {
                let k = &event.keystroke;
                let composing = v.editor.focus_handle(cx).is_focused(w)
                    && v.editor.read(cx).marked_range().is_some();
                if k.modifiers.alt || composing {
                    return;
                }
                let key = format!(
                    "{}{}{}",
                    if k.modifiers.control || k.modifiers.platform {
                        "ctrl+"
                    } else {
                        ""
                    },
                    if k.modifiers.shift { "shift+" } else { "" },
                    k.key.to_lowercase()
                );
                if v.key(&key, w, cx) {
                    cx.stop_propagation();
                    w.prevent_default();
                }
            });
        });
        let contrast = (hooks.contrast)();
        let settings = settings::Settings::load();
        let dark = settings.dark.unwrap_or_else(|| system_dark(w));
        Self {
            client,
            model: Model::default(),
            version: 0,
            target: Target::default(),
            slot,
            hooks,
            frames: 0,
            painted: false,
            window,
            standalone: false,
            offline: None,
            disabled: false,
            errors: Default::default(),
            tools: Tools::default(),
            panel: 0,
            side: 0,
            drawer: false,
            split: 0.36,
            drag: false,
            theme: Theme::new(dark, contrast, cx),
            contrast,
            pin: settings.dark,
            settings,
            settings_open: false,
            focus,
            menu: None,
            cursor: 0,
            search: false,
            field: cx.new(|cx| TextInputState::new(w, cx)),
            style_field: cx.new(|cx| TextInputState::new(w, cx)),
            comp_field: cx.new(|cx| TextInputState::new(w, cx)),
            watch_field: cx.new(|cx| TextInputState::new(w, cx)),
            style_needle: String::new(),
            comps: Default::default(),
            issues: Default::default(),
            edit: Default::default(),
            mouse: (0., 0.),
            anchor: (8., 72.),
            editor_focused: false,
            timeline: timeline::Timeline::default(),
            recordings: Default::default(),
            menu_items: vec![],
            memory: memory::MemoryView::default(),
            heap: Default::default(),
            writes: 0,
            editor: cx.new(|cx| EditorState::new(shared.clone(), w, cx)),
            shared,
            sources: sources::SourcesView::new(),
            code: cx.new(|cx| EditorState::new(code_text.clone(), w, cx)),
            code_text,
            history: vec![],
            history_at: 0,
            draft: String::new(),
            completing: false,
            _keys: keys,
            completion: None,
            level: String::new(),
            source: String::new(),
            filter: String::new(),
            selection: Selection::default(),
            folds: HashSet::new(),
            objects: HashSet::new(),
            logs: Default::default(),
            traffic: Default::default(),
            local_seq: u64::MAX - 1,
            scrolls: Default::default(),
            texts: Default::default(),
            expanded: HashSet::new(),
            depth: INITIAL_DEPTH,
            selected: None,
            pending: None,
            picking: false,
            styles: None,
            rules: None,
            matches: vec![],
            needle: String::new(),
            query_hits: vec![],
        }
    }
}

fn system_dark(w: &Window) -> bool {
    matches!(
        w.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}
