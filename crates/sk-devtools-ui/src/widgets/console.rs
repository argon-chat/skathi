use super::*;
use sk_elements::editor::{editor, EditorHandlers, EditorOptions};

#[derive(Default)]
pub struct Selection {
    pub anchor: Option<usize>,
    pub end: usize,
    pub dragging: bool,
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

fn object(text: &str) -> Option<Value> {
    let start = text.find(['{', '['])?;
    serde_json::Deserializer::from_str(&text[start..])
        .into_iter::<Value>()
        .next()?
        .ok()
}

impl Inspector {
    pub fn copy(&self, cx: &App) {
        let text = self
            .lines()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| self.selection.contains(*i))
            .map(|(_, l)| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text))
        }
    }
    pub fn console(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let level = if self.level.is_empty() {
            "All levels"
        } else {
            &self.level
        };
        let source = if self.source.is_empty() {
            "All sources"
        } else {
            &self.source
        };
        let toolbar = row()
            .border_b_1()
            .border_color(t.border)
            .bg(t.bar)
            .h(t.row + px(6.))
            .child(self.button(format!("{level} ▾"), Action::Menu(Menu::Levels), cx))
            .child(self.button(format!("{source} ▾"), Action::Menu(Menu::Sources), cx))
            .child(div().flex_1())
            .child(self.button("Copy", Action::Copy, cx))
            .child(self.button("Clear", Action::Clear, cx));
        let logs = div()
            .font_family(t.mono)
            .children(self.lines().into_iter().enumerate().map(|(i, line)| {
                let seq = line.seq;
                let open = self.objects.contains(&seq);
                let preview = object(&line.text);
                let color = match line.kind.as_str() {
                    "error" | "exception" => t.error,
                    "warn" => t.warn,
                    "result" => t.value,
                    "input" => t.accent,
                    _ => t.text,
                };
                column()
                    .id(("line", seq))
                    .tab_index(0)
                    .cursor_text()
                    .border_b_1()
                    .border_color(t.border)
                    .text_color(color)
                    .when(self.selection.contains(i), |r| r.bg(t.selection))
                    .focus_visible(move |s| s.bg(t.selection))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                            v.focus.focus(w, cx);
                            v.selection.select(i, e.modifiers.shift);
                            v.selection.dragging = true;
                            cx.notify()
                        }),
                    )
                    .on_hover(cx.listener(move |v, over: &bool, _, cx| {
                        if *over && v.selection.dragging {
                            v.selection.select(i, true);
                            cx.notify()
                        }
                    }))
                    .on_key_down(cx.listener(move |v, k: &KeyDownEvent, _, cx| {
                        if matches!(k.keystroke.key.as_str(), "enter" | "space") {
                            v.selection.select(i, k.keystroke.modifiers.shift);
                            cx.notify()
                        }
                    }))
                    .child(
                        row()
                            .min_h(t.row)
                            .items_start()
                            .child(
                                div()
                                    .w(px(86.))
                                    .flex_shrink_0()
                                    .pl_2()
                                    .text_color(if color == t.text { t.muted } else { color })
                                    .child(line.kind.clone()),
                            )
                            .child(if preview.is_some() {
                                self.button(if open { "▾" } else { "▸" }, Action::Object(seq), cx)
                                    .aria_label("Inspect object")
                                    .w(px(18.))
                                    .px_0()
                                    .into_any_element()
                            } else {
                                div().w(px(18.)).into_any_element()
                            })
                            .child(div().flex_1().min_w_0().child(styled(line))),
                    )
                    .when_some(preview.filter(|_| open), |r, obj| {
                        r.child(
                            div()
                                .pl(px(105.))
                                .text_color(t.value)
                                .child(serde_json::to_string_pretty(&obj).unwrap_or_default()),
                        )
                    })
            }));
        let options = EditorOptions {
            placeholder: "Evaluate JavaScript   ·   Tab to complete".into(),
            font_size: px(13.),
            tab_index: Some(0),
            text_color: t.text,
            placeholder_color: t.muted,
            caret_color: t.accent,
            selection_color: t.selection,
            ..Default::default()
        };
        fill()
            .border_t_1()
            .border_color(t.border)
            .child(toolbar)
            .when_some(self.errors[1].clone(), |r, e| {
                r.child(div().px_2().text_color(t.error).child(e))
            })
            .child(self.scroll("logs", &self.log_scroll, logs.id("logs")))
            .child(
                row()
                    .border_t_1()
                    .border_color(t.border)
                    .h(px(48.))
                    .px_2()
                    .gap_2()
                    .font_family(t.mono)
                    .child(div().text_color(t.accent).child("›"))
                    .child(div().flex().flex_1().min_w_0().h_full().child(editor(
                        &self.editor,
                        options,
                        EditorHandlers::default(),
                        vec![],
                        cx,
                    )))
                    .child(self.button("Run", Action::Run, cx).text_color(t.accent)),
            )
    }
}

#[test]
fn utf16_runs_and_previews() {
    assert_eq!(byte_at("😃abc", 3), 5);
    assert_eq!(object("value {\"a\":2} tail").unwrap()["a"], 2);
}
