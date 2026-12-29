use super::*;
use sk_elements::editor::{editor, EditorHandlers, EditorOptions};

#[derive(Default)]
pub struct Selection {
    pub anchor: Option<usize>,
    pub end: usize,
}
impl Selection {
    pub fn select(&mut self, i: usize, extend: bool) {
        if !extend || self.anchor.is_none() {
            self.anchor = Some(i)
        }
        self.end = i;
    }
    fn contains(&self, i: usize) -> bool {
        self.anchor
            .is_some_and(|a| (a.min(self.end)..=a.max(self.end)).contains(&i))
    }
}
fn byte_at(s: &str, utf16: usize) -> usize {
    let mut at = 0;
    for (i, c) in s.char_indices() {
        if at >= utf16 {
            return i;
        }
        at += c.len_utf16()
    }
    s.len()
}
fn styled(line: &LogEntry) -> StyledText {
    let mut runs = vec![];
    let styles = line.styles.as_deref().unwrap_or_default();
    for (i, run) in styles.iter().enumerate() {
        let start = byte_at(&line.text, run.at);
        let end = styles
            .get(i + 1)
            .map_or(line.text.len(), |r| byte_at(&line.text, r.at));
        if start >= end {
            continue;
        }
        let mut style = HighlightStyle::default();
        for (k, v) in run.css.split(';').filter_map(|s| s.split_once(':')) {
            let color = sk_css::parse_color(v).map(|[r, g, b, a]| Hsla::from(Rgba { r, g, b, a }));
            match k.trim() {
                "color" => style.color = color,
                "background" | "background-color" => style.background_color = color,
                "font-weight" if matches!(v.trim(), "bold" | "700") => {
                    style.font_weight = Some(FontWeight::BOLD)
                }
                "font-style" if v.trim() == "italic" => style.font_style = Some(FontStyle::Italic),
                _ => {}
            }
        }
        runs.push((start..end, style))
    }
    StyledText::new(line.text.clone()).with_highlights(runs)
}

pub const INPUT_LINE: f32 = 18.;

impl Inspector {
    pub fn input_height(&self) -> f32 {
        let lines = self.shared.core.borrow().doc().text().matches('\n').count() + 1;
        lines.clamp(1, 8) as f32 * INPUT_LINE + 17.
    }
    fn scalar(&self, v: &Value) -> Div {
        let t = self.theme;
        let (color, text) = match v {
            Value::String(s) => (t.string, format!("\"{s}\"")),
            Value::Number(n) => (t.number, n.to_string()),
            Value::Bool(b) => (t.keyword, b.to_string()),
            Value::Null => (t.subtle, "null".into()),
            _ => (t.text, v.to_string()),
        };
        div().text_color(color).child(self.selectable(text))
    }
    fn summary(&self, v: &Value) -> Div {
        let t = self.theme;
        let punctuation = |s: &'static str| div().child(self.selectable(s));
        let mut out = row().text_color(t.text);
        match v {
            Value::Array(a) => {
                out = out.child(
                    div()
                        .text_color(t.muted)
                        .child(self.selectable(format!("Array({}) ", a.len()))),
                );
                let mut items = row().child(punctuation("["));
                for (i, x) in a.iter().take(4).enumerate() {
                    if i > 0 {
                        items = items.child(punctuation(", "));
                    }
                    items = items.child(match x {
                        Value::Array(_) => punctuation("[…]"),
                        Value::Object(_) => punctuation("{…}"),
                        _ => self.scalar(x),
                    });
                }
                if a.len() > 4 {
                    items = items.child(punctuation(", …"));
                }
                out.child(items.child(punctuation("]")))
            }
            Value::Object(o) => {
                let mut items = row().child(punctuation("{"));
                for (i, (k, x)) in o.iter().take(3).enumerate() {
                    items = items
                        .when(i > 0, |r| r.child(punctuation(", ")))
                        .child(
                            div()
                                .text_color(t.muted)
                                .child(self.selectable(format!("{k}: "))),
                        )
                        .child(match x {
                            Value::Array(_) => punctuation("[…]"),
                            Value::Object(_) => punctuation("{…}"),
                            _ => self.scalar(x),
                        });
                }
                if o.len() > 3 {
                    items = items.child(punctuation(", …"));
                }
                out.child(items.child(punctuation("}")))
            }
            _ => out.child(self.scalar(v)),
        }
    }
    pub fn object(&self, path: String, key: &str, v: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let content = column().font_family(t.mono);
        let line = row().items_start().min_h(px(18.));
        let key_label = (!key.is_empty()).then(|| {
            row()
                .child(
                    div()
                        .text_color(t.property)
                        .child(self.selectable(key.to_owned())),
                )
                .child(div().text_color(t.subtle).child(self.selectable(": ")))
        });
        if !v.is_array() && !v.is_object() {
            return content.child(
                line.child(div().w(px(14.)).flex_none())
                    .children(key_label)
                    .child(self.scalar(v)),
            );
        }
        let open = self.objects.contains(&path);
        let mut content = content.child(
            self.clickable(
                SharedString::from(format!("object-{path}")),
                Action::Object(path.clone()),
                cx,
            )
            .aria_label(if open { "Collapse" } else { "Expand" })
            .aria_expanded(open)
            .min_h(px(18.))
            .rounded(px(2.))
            .border_0()
            .child(
                row()
                    .w(px(14.))
                    .flex_none()
                    .justify_center()
                    .text_color(t.subtle)
                    .child(
                        icon(if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .size(px(12.)),
                    ),
            )
            .children(key_label)
            .child(self.summary(v)),
        );
        if open {
            let children = v
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(i, x)| (i.to_string(), x))
                .chain(
                    v.as_object()
                        .into_iter()
                        .flatten()
                        .map(|(k, x)| (k.clone(), x)),
                );
            let mut nested = column()
                .ml(px(6.))
                .pl(px(8.))
                .border_l_1()
                .border_color(t.border);
            for (i, (k, x)) in children.take(512).enumerate() {
                nested = nested.child(self.object(format!("{path}/{i}"), &k, x, cx))
            }
            if v.as_array().is_some_and(|a| a.len() > 512)
                || v.as_object().is_some_and(|a| a.len() > 512)
            {
                nested = nested.child(
                    div()
                        .text_color(t.muted)
                        .font_family(t.ui)
                        .child("Showing the first 512 entries"),
                )
            }
            content = content.child(nested)
        }
        content
    }
    pub fn preview(&self, line: &LogEntry, cx: &Context<Self>) -> Div {
        let mut content = row().flex_wrap().min_w_0().flex_1().items_start().gap_x_1();
        let mut at = 0;
        let previews = match &line.objects {
            None => sk_devtools_client::previews(&line.text),
            Some(offsets) => offsets
                .iter()
                .take(64)
                .filter_map(|offset| {
                    let start = byte_at(&line.text, *offset);
                    let mut stream = serde_json::Deserializer::from_str(&line.text[start..])
                        .into_iter::<Value>();
                    let value = stream.next()?.ok()?;
                    Some((start..start + stream.byte_offset(), value))
                })
                .collect(),
        };
        for (i, (range, obj)) in previews.into_iter().enumerate() {
            if range.start < at {
                continue;
            }
            if range.start > at {
                let mut prefix = line.clone();
                prefix.text = line.text[at..range.start].trim_end().into();
                if !prefix.text.is_empty() {
                    content = content.child(self.log_text(&prefix));
                }
            }
            content = content.child(self.object(format!("log/{}/{i}", line.seq), "", &obj, cx));
            at = range.end;
        }
        if at == 0 {
            if line.kind == "result" && line.objects.as_ref().is_some_and(Vec::is_empty) {
                content.child(match serde_json::from_str::<Value>(&line.text) {
                    Ok(v) => self.scalar(&v),
                    Err(_) => div().child(self.selectable(line.text.clone())),
                })
            } else {
                content.child(self.log_text(line))
            }
        } else {
            content.child(self.selectable(line.text[at..].to_string()))
        }
    }
    fn log_text(&self, line: &LogEntry) -> Selectable {
        self.selectable_styled(line.text.clone().into(), styled(line))
    }
    /// The selected text, or else the selected lines of the console.
    pub fn copyable(&self) -> String {
        let selected = self.selected_text();
        if !selected.is_empty() {
            return selected;
        }
        self.lines()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| self.selection.contains(*i))
            .map(|(_, l)| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn copy(&self, cx: &App) {
        let text = self.copyable();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text))
        }
    }
    pub fn several_sources(&self) -> bool {
        self.sources().len() > 2
    }
    pub fn console(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let level = if self.level.is_empty() {
            "All levels"
        } else {
            &self.level
        };
        let several = self.several_sources();
        let source = if self.source.is_empty() {
            "All sources"
        } else {
            &self.source
        };
        let toolbar = row()
            .border_b_1()
            .border_color(t.border)
            .bg(t.bar)
            .h(px(32.))
            .px_2()
            .gap_1()
            .child(self.tip_key(
                self.icon_button(Icon::Ban, "Clear console", Action::Clear, cx),
                "Clear console",
                Some("Ctrl+L"),
            ))
            .child(self.divider())
            .child(self.dropdown(level, Action::Menu(Menu::Levels), cx))
            .when(several || !self.source.is_empty(), |r| {
                r.child(self.dropdown(source, Action::Menu(Menu::Sources), cx))
            })
            .child(self.divider())
            .child(self.tip(
                self.icon_toggle(
                    Icon::Clock,
                    "Show timestamps",
                    self.settings.timestamps,
                    Action::Setting(Setting::Timestamps),
                    cx,
                ),
                "Show timestamps",
            ))
            .child(self.tip(
                self.chip(
                    "Preserve log",
                    self.settings.preserve_log,
                    Action::Setting(Setting::PreserveLog),
                    cx,
                ),
                "Keep messages when the app reloads or starts again",
            ))
            .child(div().flex_1())
            .when(self.selection.anchor.is_some(), |r| {
                r.child(self.tip(
                    self.icon_button(Icon::Copy, "Copy selected lines", Action::Copy, cx),
                    "Copy selected lines",
                ))
            });
        let lines = self.lines();
        let count = lines.len();
        let logs = div().font_family(t.mono).text_size(px(12.)).children(
            lines.into_iter().enumerate().map(|(i, line)| {
                let message = line.text.clone();
                let (color, glyph, tint) = match line.kind.as_str() {
                    "error" | "exception" => (t.error, Some(Icon::Error), Some(t.error)),
                    "warn" => (t.warn, Some(Icon::Warning), Some(t.warn)),
                    "input" => (t.text, Some(Icon::Prompt), None),
                    "result" => (t.text, Some(Icon::Result), None),
                    "info" => (t.text, Some(Icon::Info), None),
                    "reload" => (t.muted, Some(Icon::Refresh), None),
                    "clear" => (t.muted, Some(Icon::Ban), None),
                    _ => (t.text, None, None),
                };
                let selected = self.selection.contains(i);
                row()
                    .id(("line", line.seq))
                    .tab_index(0)
                    .cursor_text()
                    .items_start()
                    .min_h(px(22.))
                    .py(px(2.))
                    .pl_2()
                    .pr_3()
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(match tint {
                        Some(c) => c.opacity(0.2),
                        None => t.border,
                    })
                    .text_color(color)
                    .when_some(tint, |r, c| {
                        r.bg(c.opacity(if t.dark { 0.08 } else { 0.06 }))
                    })
                    .when(selected, |r| r.bg(t.selection))
                    .focus_visible(move |s| s.bg(t.selection))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                            v.focus.focus(w, cx);
                            v.selection = Selection::default();
                            v.texts.borrow_mut().press_near(LOGS, e.position);
                            cx.notify()
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                            v.mouse = (f32::from(e.position.x), f32::from(e.position.y));
                            let copy = Action::CopyText(message.clone());
                            v.act(Action::RowMenu(vec![("Copy message".into(), copy)]), w, cx)
                        }),
                    )
                    .on_key_down(cx.listener(move |v, k: &KeyDownEvent, _, cx| {
                        if matches!(k.keystroke.key.as_str(), "enter" | "space") {
                            v.texts.borrow_mut().clear();
                            v.selection.select(i, k.keystroke.modifiers.shift);
                            cx.notify()
                        }
                    }))
                    .child(
                        row()
                            .w(px(14.))
                            .h(px(18.))
                            .flex_none()
                            .justify_center()
                            .when_some(glyph, |r, g| {
                                r.child(icon(g).size(px(12.)).text_color(match tint {
                                    Some(c) => c,
                                    None if line.kind == "input" => t.accent,
                                    None => t.subtle,
                                }))
                            }),
                    )
                    .children(self.log_time(line))
                    .child(self.log_body(line, cx))
                    .children(self.log_origin(line, cx))
                    .when(several && self.source.is_empty(), |r| {
                        r.child(
                            div()
                                .flex_none()
                                .font_family(t.ui)
                                .text_size(px(11.))
                                .text_color(t.subtle)
                                .child(line.source.clone()),
                        )
                    })
            }),
        );
        let panel = fill()
            .bg(t.surface)
            .child(toolbar)
            .when_some(self.errors[1].clone(), |r, e| {
                r.child(
                    row()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .text_color(t.error)
                        .bg(t.error.opacity(0.08))
                        .child(icon(Icon::Error).size(px(14.)))
                        .child(self.selectable(e)),
                )
            })
            .child(if count == 0 {
                self.empty(
                    Icon::Terminal,
                    if self.model.logs.is_empty() {
                        "Console is empty"
                    } else {
                        "No messages match"
                    },
                    if self.model.logs.is_empty() && self.mini_aot() {
                        "Messages the app logs appear here."
                    } else if self.model.logs.is_empty() {
                        "Messages the app logs appear here. Evaluate JavaScript below."
                    } else {
                        "Change the level, source or filter to see more messages."
                    },
                )
            } else {
                fill().child(self.scroll(LOGS, logs))
            });
        if self.mini_aot() {
            return panel.child(
                row()
                    .flex_none()
                    .border_t_1()
                    .border_color(t.border)
                    .text_color(t.muted)
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(icon(Icon::Info).size(px(14.)))
                    .child(self.selectable(sk_devtools_proto::MINI_NO_EVAL)),
            );
        }
        let options = EditorOptions {
            placeholder: match self.paused_in() {
                Some(function) => format!("Evaluate in {function}").into(),
                None => "Evaluate JavaScript".into(),
            },
            font_size: px(12.),
            tab_index: Some(0),
            text_color: t.text,
            placeholder_color: t.subtle,
            caret_color: t.accent,
            selection_color: t.selected,
            ..Default::default()
        };
        let height = self.input_height();
        let focused = self.editor_focused;
        panel.child(
            row()
                .id("console-input")
                .border_t_1()
                .border_color(if focused {
                    t.focus.opacity(0.6)
                } else {
                    t.border
                })
                .h(px(height))
                .flex_none()
                .pl_2()
                .pr_1()
                .pt(px(8.))
                .gap(px(6.))
                .items_start()
                .cursor_text()
                .font_family(t.mono)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, w, cx| v.editor.focus_handle(cx).focus(w, cx)),
                )
                .child(
                    row()
                        .w(px(14.))
                        .h(px(INPUT_LINE))
                        .flex_none()
                        .justify_center()
                        .child(icon(Icon::Prompt).size(px(12.)).text_color(t.accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(height - 17.))
                        .line_height(px(INPUT_LINE))
                        .child(editor(
                            &self.editor,
                            options,
                            EditorHandlers::default(),
                            vec![],
                            cx,
                        )),
                )
                .child(
                    div().mt(px(-4.)).child(
                        self.tip_key(
                            self.icon_base(Icon::Play, "Run", Action::Run, cx)
                                .text_color(t.accent)
                                .hover(move |s| s.bg(t.selection).text_color(t.accent)),
                            "Run · Shift+Enter for a new line",
                            Some("Enter"),
                        ),
                    ),
                ),
        )
    }
}

#[test]
fn utf16_runs_and_previews() {
    assert_eq!(byte_at("😃abc", 3), 5);
    assert_eq!(
        sk_devtools_client::previews("value {\"a\":2} tail")[0].1["a"],
        2
    );
}
