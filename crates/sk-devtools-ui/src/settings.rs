use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    /// `None` follows the system.
    pub dark: Option<bool>,
    /// Comments (Vue's anchors) and whitespace-only text in the Elements tree.
    pub internal: bool,
    /// The inspected app draws every frame and never pauses as a hidden page.
    pub awake: bool,
}

fn path() -> Option<PathBuf> {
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
        }
    }
    pub fn save(&self) {
        let Some(path) = path() else { return };
        let v = json!({
            "theme": match self.dark { Some(true) => "dark", Some(false) => "light", None => "system" },
            "internalNodes": self.internal,
            "keepAwake": self.awake,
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

impl Inspector {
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
            .child(self.settings_group(
                "Emulation",
                Some("Override the CSS media features the app's stylesheets match."),
            ))
            .children(self.media_rows(cx));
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
            .child(
                div()
                    .id("settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .child(content),
            )
    }
}
