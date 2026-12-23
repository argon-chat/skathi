use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `None` follows the system.
    pub dark: Option<bool>,
    /// Comments (Vue's anchors) and whitespace-only text in the Elements tree.
    pub internal: bool,
    /// The inspected app draws every frame and never pauses as a hidden page.
    pub awake: bool,
    pub timestamps: bool,
    pub preserve_log: bool,
    /// The URL that opens a source file; `{file}`, `{line}` and `{column}` are filled in.
    pub editor: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: None,
            internal: false,
            awake: false,
            timestamps: false,
            preserve_log: false,
            editor: logs::EDITORS[0].1.into(),
        }
    }
}

pub fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Some(file) = std::env::var_os("SK_DEVTOOLS_SETTINGS") {
        return Some(file.into());
    }
    let dir = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(dir.join("skathi-devtools").join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        let Some(v) = path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            return Self::default();
        };
        Self {
            dark: match v["theme"].as_str() {
                Some("dark") => Some(true),
                Some("light") => Some(false),
                _ => None,
            },
            internal: v["internalNodes"] == true,
            awake: v["keepAwake"] == true,
            timestamps: v["timestamps"] == true,
            preserve_log: v["preserveLog"] == true,
            editor: v["editor"]
                .as_str()
                .filter(|url| url.contains("{file}"))
                .map_or_else(|| Self::default().editor, str::to_owned),
        }
    }
    pub fn save(&self) {
        let Some(path) = path() else { return };
        let v = json!({
            "theme": match self.dark { Some(true) => "dark", Some(false) => "light", None => "system" },
            "internalNodes": self.internal,
            "keepAwake": self.awake,
            "timestamps": self.timestamps,
            "preserveLog": self.preserve_log,
            "editor": self.editor,
        });
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, format!("{v:#}\n")) {
            eprintln!(
                "Cannot save the devtools settings to {}: {e}",
                path.display()
            );
        }
    }
}

const SIZES: [(&str, f64, f64); 3] = [
    ("Phone 390×844", 390., 844.),
    ("Tablet 820×1180", 820., 1180.),
    ("Desktop 1280×800", 1280., 800.),
];

/// The `rendering` arguments with their rows in Settings.
pub const OVERLAYS: [(&str, &str, &str); 5] = [
    (
        "paint",
        "Paint flashing",
        "Flash in green what a frame drew differently from the frame before.",
    ),
    (
        "shifts",
        "Layout shift regions",
        "Flash in violet the elements layout moved within their parent. Scrolling, CSS transforms and resizing the window do not count.",
    ),
    (
        "layers",
        "Layer borders",
        "Outline what is composited apart: layers prerendered together (orange) or in a pass of their own (pink), backdrop readers (cyan) and shader effects (lime).",
    ),
    (
        "hits",
        "Hit-test boxes",
        "Outline in blue the boxes that take the pointer for elements with mouse, pointer, touch or wheel listeners.",
    ),
    (
        "meter",
        "Frame meter",
        "Frames drawn in the last second and the time each took, in the bottom right corner of the app. The line is the display's refresh interval.",
    ),
];

const RATIOS: [f64; 4] = [1., 1.5, 2., 3.];

impl Inspector {
    fn emulation_line(&self, label: &'static str) -> Div {
        let t = self.theme;
        row()
            .px_3()
            .min_h(px(36.))
            .gap_1()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .child(
                div()
                    .w(px(172.))
                    .flex_none()
                    .font_family(t.mono)
                    .text_size(px(11.))
                    .child(label),
            )
    }
    fn size_row(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let state = self.tools.get("emulate");
        let resized = state["resizedFrom"].is_object();
        let (w, h) = (
            state["width"].as_f64().unwrap_or(0.),
            state["height"].as_f64().unwrap_or(0.),
        );
        let mut line = self
            .emulation_line("window size")
            .flex_wrap()
            .child(self.chip(
                "Original",
                !resized,
                Action::Send(json!({"cmd":"emulate","width":0,"height":0})),
                cx,
            ));
        for (label, width, height) in SIZES {
            let on = resized && (w - width).abs() < 1. && (h - height).abs() < 1.;
            line = line.child(self.chip(
                label,
                on,
                Action::Send(json!({"cmd":"emulate","width":width,"height":height})),
                cx,
            ));
        }
        let custom = resized
            && !SIZES
                .iter()
                .any(|(_, a, b)| (w - a).abs() < 1. && (h - b).abs() < 1.);
        line.child(self.chip(
            if custom { "Custom ✓" } else { "Custom…" },
            custom,
            Action::Prompt(
                "Window size · width×height in CSS px",
                json!({"cmd":"emulate"}),
                format!("{w:.0}×{h:.0}"),
            ),
            cx,
        ))
        .when(resized, |r| {
            r.child(
                div()
                    .ml_2()
                    .text_color(t.muted)
                    .child(format!("{w:.0} × {h:.0}")),
            )
        })
    }
    fn dpr_row(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let state = self.tools.get("emulate");
        let line = self.emulation_line("device pixel ratio");
        let Some(dpr) = state["dpr"].as_f64() else {
            return line.when(state.is_object(), |r| {
                r.child(
                    div()
                        .text_color(t.muted)
                        .child("Unavailable: this app only draws at its display's ratio."),
                )
            });
        };
        let display = state["displayDpr"].as_f64();
        let is = |ratio: f64| display.is_some() && (dpr - ratio).abs() < 0.005;
        let mut line = line.child(self.chip(
            &format!("Display {}", display.unwrap_or(dpr)),
            display.is_none(),
            Action::Send(json!({"cmd":"emulate","dpr":0})),
            cx,
        ));
        for ratio in RATIOS {
            line = line.child(self.chip(
                &format!("{ratio}"),
                is(ratio),
                Action::Send(json!({"cmd":"emulate","dpr":ratio})),
                cx,
            ));
        }
        let custom = display.is_some() && !RATIOS.into_iter().any(is);
        line.child(self.chip(
            &if custom {
                format!("Custom {} ✓", (dpr * 100.).round() / 100.)
            } else {
                "Custom…".into()
            },
            custom,
            Action::Prompt(
                "Device pixel ratio · 0.25 to 5",
                json!({"cmd":"emulate","dpr":dpr}),
                format!("{}", (dpr * 100.).round() / 100.),
            ),
            cx,
        ))
    }
    fn cpu_row(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let cpu = self.tools.get("emulate")["cpu"].as_f64().unwrap_or(1.);
        let mut line = self.emulation_line("CPU throttling");
        for (label, factor) in [
            ("Off", 1.),
            ("2× slower", 2.),
            ("4× slower", 4.),
            ("6× slower", 6.),
        ] {
            line = line.child(self.chip(
                label,
                (cpu - factor).abs() < 0.01,
                Action::Send(json!({"cmd":"emulate","cpu":factor})),
                cx,
            ));
        }
        line.when(cpu > 1., |r| {
            r.child(
                div()
                    .ml_2()
                    .text_color(t.muted)
                    .child("Script and frame work take this much longer."),
            )
        })
    }
    fn overlay_rows(&self, cx: &Context<Self>) -> Vec<Div> {
        let t = self.theme;
        if !self.has("rendering") {
            return vec![column()
                .px_3()
                .py(px(10.))
                .gap(px(2.))
                .text_color(t.muted)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Rendering overlays"),
                )
                .child(self.selectable(
                    "Unavailable: this app runs a Skathi without paint flashing, borders and the frame meter.",
                ))];
        }
        let state = self.tools.get("rendering");
        OVERLAYS
            .iter()
            .map(|(name, title, body)| {
                div().child(self.setting_row(
                    title,
                    title,
                    *body,
                    state[*name] == true,
                    Action::Overlay(name),
                    cx,
                ))
            })
            .collect()
    }
    fn toggle_switch(&self, on: bool) -> Div {
        let t = self.theme;
        row()
            .w(px(30.))
            .h(px(18.))
            .flex_none()
            .px(px(3.))
            .rounded(px(9.))
            .when(on, |r| r.justify_end().bg(t.accent))
            .when(!on, |r| r.bg(t.strong.opacity(0.7)))
            .child(div().size(px(12.)).rounded(px(6.)).bg(if on {
                t.on_accent
            } else if t.dark {
                t.muted
            } else {
                t.surface
            }))
    }
    fn setting_row(
        &self,
        id: &'static str,
        title: &'static str,
        body: impl Into<SharedString>,
        on: bool,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.clickable(SharedString::from(id), action, cx)
            .role(Role::Switch)
            .aria_label(title)
            .aria_toggled(on.into())
            .items_start()
            .gap_4()
            .px_3()
            .py(px(10.))
            .hover(move |s| s.bg(t.hover))
            .child(
                column()
                    .flex_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_color(t.text)
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(div().text_color(t.muted).child(body.into())),
            )
            .child(div().pt(px(1.)).child(self.toggle_switch(on)))
    }
    fn settings_group(&self, title: &'static str, note: Option<&'static str>) -> Div {
        let t = self.theme;
        column()
            .pt_5()
            .pb_1()
            .px_3()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.subtle)
                    .child(title.to_uppercase()),
            )
            .when_some(note, |c, n| c.child(div().text_color(t.muted).child(n)))
    }
    pub fn settings_view(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let holds: Vec<String> = array(&self.tools.get("awake")["holds"])
            .iter()
            .map(text)
            .collect();
        let awake_note = if self.version < 2 {
            "Needs a newer host.".to_owned()
        } else if holds.iter().any(|h| h == "recording") && !self.settings.awake {
            "A timeline recording holds the app awake until it stops.".to_owned()
        } else if self.settings.awake {
            "On while DevTools is connected. Disconnecting lets the app pace itself again."
                .to_owned()
        } else {
            "Off: an idle app slows its frame clock, and a covered or minimised window pauses as a hidden page.".to_owned()
        };
        let theme = self.pin;
        let content = column()
            .w_full()
            .max_w(px(720.))
            .pb_6()
            .child(self.settings_group("Appearance", None))
            .child(
                row()
                    .px_3()
                    .py(px(10.))
                    .gap_4()
                    .child(
                        column()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Theme"),
                            )
                            .child(div().text_color(t.muted).child("Follow the system, or keep DevTools light or dark.")),
                    )
                    .child(
                        row()
                            .gap_1()
                            .child(self.chip("System", theme.is_none(), Action::Pin(None), cx))
                            .child(self.chip("Light", theme == Some(false), Action::Pin(Some(false)), cx))
                            .child(self.chip("Dark", theme == Some(true), Action::Pin(Some(true)), cx)),
                    ),
            )
            .child(self.settings_group("Elements", None))
            .child(self.setting_row(
                "setting-internal",
                "Show internal nodes",
                "Vue's comment anchors (v-if, fragments, teleports) and whitespace-only text, dimmed in the tree. Hidden by default, as they hold nothing a page shows.",
                self.settings.internal,
                Action::Setting(Setting::Internal),
                cx,
            ))
            .child(self.settings_group("Console", None))
            .child(self.setting_row(
                "setting-timestamps",
                "Show timestamps",
                "The local time each message was logged at.",
                self.settings.timestamps,
                Action::Setting(Setting::Timestamps),
                cx,
            ))
            .child(self.setting_row(
                "setting-preserve-log",
                "Preserve log",
                "Keep messages when the app reloads, clears its console or starts again under sk dev.",
                self.settings.preserve_log,
                Action::Setting(Setting::PreserveLog),
                cx,
            ))
            .child(self.editor_row(cx))
            .child(self.settings_group("Rendering", None))
            .child(self.setting_row(
                "setting-awake",
                "Keep the app awake",
                format!(
                    "Turn off idle pacing: the app draws every frame and stays a visible page when its window is covered or minimised. {awake_note}"
                ),
                self.settings.awake,
                Action::Setting(Setting::Awake),
                cx,
            ))
            .children(self.overlay_rows(cx))
            .child(self.settings_group(
                "Emulation",
                Some("Override the media features the app's stylesheets and matchMedia see, its window size and pixel ratio, and its CPU speed. All of it ends when DevTools disconnects."),
            ))
            .when_some(self.errors[5].clone(), |c, e| {
                c.child(
                    row()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .bg(t.error.opacity(0.08))
                        .text_color(t.error)
                        .child(icon(Icon::Error).size(px(14.)))
                        .child(self.selectable(e)),
                )
            })
            .children(self.media_rows(cx))
            .child(self.size_row(cx))
            .child(self.dpr_row(cx))
            .child(self.cpu_row(cx));
        fill()
            .child(
                self.toolbar()
                    .child(
                        icon(Icon::Settings)
                            .size(px(14.))
                            .ml_1()
                            .text_color(t.muted),
                    )
                    .child(
                        div()
                            .pl_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Settings"),
                    )
                    .child(div().flex_1())
                    .child(self.tip_key(
                        self.icon_button(
                            Icon::Close,
                            "Close settings",
                            Action::Settings(false),
                            cx,
                        ),
                        "Close settings",
                        Some("Esc"),
                    )),
            )
            .child(self.scroll("settings", div().px_4().child(content)))
    }
}
