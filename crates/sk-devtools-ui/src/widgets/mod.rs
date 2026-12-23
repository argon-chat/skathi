use super::*;
use sk_elements::{Scrollbar, ScrollbarStyle, TextInputHandlers, TextInputOptions};
mod console;
mod scroll;
mod select;
mod tree;
pub use console::*;
pub use scroll::*;
pub use select::*;
pub use tree::TREE;

pub fn row() -> Div {
    div().flex().flex_row().items_center().flex_shrink_0()
}
pub fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub fn fill() -> Div {
    column().flex_1().overflow_hidden()
}

/// A key as it is on a keyboard, each of those held together in a frame of its own.
fn keys(keys: &'static str, t: Theme) -> Div {
    let names = keys.split('+').map(|key| match key {
        "Ctrl" if cfg!(target_os = "macos") => "⌘",
        "Delete" => "Del",
        key => key,
    });
    let caps = names.map(|name| {
        row()
            .justify_center()
            .h(px(16.))
            .min_w(px(16.))
            .px(px(4.))
            .rounded(px(3.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .text_size(px(10.))
            .line_height(px(14.))
            .text_color(t.muted)
            .child(name)
    });
    row().gap(px(3.)).children(caps)
}

struct Tip(String, Option<&'static str>, Theme);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.2;
        row()
            .gap_2()
            .rounded(px(4.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border)
            .shadow_md()
            .text_color(t.text)
            .font_family(t.ui)
            .text_size(px(12.))
            .line_height(px(16.))
            .px_2()
            .py_1()
            .child(self.0.clone())
            .when_some(self.1, |r, key| r.child(keys(key, t)))
    }
}
impl Inspector {
    pub fn clickable(&self, id: SharedString, action: Action, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let key_action = action.clone();
        let caption = cfg!(windows) && matches!(action, Action::Min | Action::Max | Action::Close);
        row()
            .id(id)
            .role(Role::Button)
            .tab_index(0)
            .cursor_pointer()
            .rounded(px(4.))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(!caption, |b| b.active(move |s| s.bg(t.pressed)))
            .focus_visible(move |s| s.border_color(t.focus))
            .on_key_down(cx.listener(move |v, k: &KeyDownEvent, w, cx| {
                if matches!(k.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    v.act(key_action.clone(), w, cx)
                }
            }))
            .on_click(cx.listener(move |v, _, w, cx| {
                cx.stop_propagation();
                v.act(action.clone(), w, cx)
            }))
    }
    pub fn button(
        &self,
        label: impl Into<SharedString>,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let label = label.into();
        let id = SharedString::from(format!("{action:?}-{label}"));
        let t = self.theme;
        self.clickable(id, action, cx)
            .hover(move |s| s.bg(t.hover))
            .aria_label(label.clone())
            .h(px(24.))
            .px_2()
            .gap_1()
            .justify_center()
            .child(label)
    }
    pub fn icon_base(
        &self,
        glyph: Icon,
        label: &str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = SharedString::from(format!("{action:?}-{glyph:?}-{label}"));
        self.clickable(id, action, cx)
            .aria_label(SharedString::from(label.to_owned()))
            .size(px(24.))
            .flex_none()
            .justify_center()
            .child(icon(glyph))
    }
    pub fn icon_button(
        &self,
        glyph: Icon,
        label: &str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.icon_base(glyph, label, action, cx)
            .text_color(t.muted)
            .hover(move |s| s.bg(t.hover).text_color(t.text))
    }
    pub fn labeled(
        &self,
        glyph: Icon,
        label: &str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let id = SharedString::from(format!("{action:?}-{glyph:?}-{label}"));
        self.clickable(id, action, cx)
            .hover(move |s| s.bg(t.hover))
            .aria_label(SharedString::from(label.to_owned()))
            .h(px(24.))
            .pl(px(6.))
            .pr_2()
            .gap(px(6.))
            .child(icon(glyph).size(px(14.)).text_color(t.muted))
            .child(SharedString::from(label.to_owned()))
    }
    pub fn primary(&self, label: &str, action: Action, cx: &Context<Self>) -> Stateful<Div> {
        self.filled(label, self.theme.accent, action, cx)
    }
    pub fn danger(&self, label: &str, action: Action, cx: &Context<Self>) -> Stateful<Div> {
        self.filled(label, self.theme.error, action, cx)
    }
    fn filled(
        &self,
        label: &str,
        color: Hsla,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let label = SharedString::from(label.to_owned());
        self.clickable(
            SharedString::from(format!("{action:?}-{label}")),
            action,
            cx,
        )
        .aria_label(label.clone())
        .h(px(24.))
        .justify_center()
        .child(label)
        .px_3()
        .bg(color)
        .text_color(t.on_accent)
        .font_weight(FontWeight::MEDIUM)
        .hover(move |s| s.bg(color.opacity(0.88)))
        .active(move |s| s.bg(color.opacity(0.76)))
    }
    pub fn tip(&self, button: Stateful<Div>, text: impl Into<String>) -> Stateful<Div> {
        self.tip_key(button, text, None)
    }
    pub fn tip_key(
        &self,
        button: Stateful<Div>,
        text: impl Into<String>,
        key: Option<&'static str>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let text = text.into();
        button.tooltip(move |_, cx| cx.new(|_| Tip(text.clone(), key, t)).into())
    }
    pub fn icon_toggle(
        &self,
        glyph: Icon,
        label: &str,
        active: bool,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.icon_base(glyph, label, action, cx)
            .role(Role::CheckBox)
            .aria_toggled(active.into())
            .when(active, |b| {
                b.bg(t.selection)
                    .text_color(t.accent)
                    .hover(move |s| s.bg(t.selected).text_color(t.accent))
            })
            .when(!active, |b| {
                b.text_color(t.muted)
                    .hover(move |s| s.bg(t.hover).text_color(t.text))
            })
    }
    pub fn chip(
        &self,
        label: &str,
        active: bool,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let label = SharedString::from(label.to_owned());
        self.clickable(
            SharedString::from(format!("{action:?}-{label}")),
            action,
            cx,
        )
        .aria_label(label.clone())
        .justify_center()
        .child(label)
        .role(Role::CheckBox)
        .aria_toggled(active.into())
        .h(px(20.))
        .px_2()
        .rounded(px(10.))
        .text_size(px(11.))
        .text_color(if active { t.accent } else { t.muted })
        .when(active, |b| {
            b.bg(t.selection)
                .border_color(t.accent.opacity(0.35))
                .hover(move |s| s.bg(t.selected))
        })
        .when(!active, |b| {
            b.hover(move |s| s.bg(t.hover).text_color(t.text))
        })
    }
    pub fn dropdown(&self, label: &str, action: Action, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let id = SharedString::from(format!("{action:?}-{label}"));
        self.clickable(id, action, cx)
            .hover(move |s| s.bg(t.hover))
            .aria_label(SharedString::from(label.to_owned()))
            .h(px(24.))
            .pl_2()
            .pr_1()
            .gap_1()
            .text_color(t.text)
            .child(SharedString::from(label.to_owned()))
            .child(icon(Icon::ChevronDown).size(px(14.)).text_color(t.muted))
    }
    pub fn divider(&self) -> Div {
        div()
            .w(px(1.))
            .h(px(16.))
            .mx_1()
            .flex_none()
            .bg(self.theme.border)
    }
    pub fn badge(&self, label: impl Into<SharedString>, color: Hsla) -> Div {
        row()
            .h(px(16.))
            .px(px(6.))
            .rounded(px(8.))
            .bg(color.opacity(0.12))
            .text_color(color)
            .text_size(px(10.))
            .font_weight(FontWeight::MEDIUM)
            .child(label.into())
    }
    pub fn empty(&self, glyph: Icon, title: &str, body: &str) -> Div {
        let t = self.theme;
        column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .child(
                row()
                    .size(px(40.))
                    .rounded(px(20.))
                    .justify_center()
                    .bg(t.bar)
                    .text_color(t.subtle)
                    .child(icon(glyph).size(px(20.))),
            )
            .child(
                div()
                    .text_color(t.text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(title.to_owned())),
            )
            .child(
                div()
                    .max_w(px(360.))
                    .text_center()
                    .text_color(t.muted)
                    .child(SharedString::from(body.to_owned())),
            )
    }
    pub fn tabs(&self, side: bool, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let (names, current) = if side {
            (SIDES, self.side)
        } else {
            (PANELS, self.panel)
        };
        row().h_full().child(
            row()
                .h_full()
                .id(if side {
                    "side-tab-list"
                } else {
                    "panel-tab-list"
                })
                .role(Role::TabList)
                .children(names.iter().enumerate().map(|(i, name)| {
                    let selected = i == current && (side || !self.settings_open);
                    self.clickable(
                        SharedString::from(format!("tab-{side}-{name}")),
                        if side {
                            Action::Side(i)
                        } else {
                            Action::Panel(i)
                        },
                        cx,
                    )
                    .aria_label(*name)
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .relative()
                    .h_full()
                    .px_3()
                    .rounded(px(0.))
                    .gap_1p5()
                    .text_color(if selected { t.text } else { t.muted })
                    .hover(move |s| s.bg(t.hover).text_color(t.text))
                    .child(*name)
                    .when(
                        !side && i == issues::ISSUES && self.issue_count() > 0,
                        |b| b.child(self.badge(self.issue_count().to_string(), t.warn)),
                    )
                    .when(!side && i == 2 && self.conditioned(), |b| {
                        b.child(icon(Icon::Warning).size(px(12.)).text_color(t.warn))
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_2()
                            .right_2()
                            .h(px(2.))
                            .rounded_t(px(2.))
                            .when(selected, |b| b.bg(t.accent)),
                    )
                })),
        )
    }
    pub fn splitter(&self, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id("splitter")
            .tab_index(0)
            .role(Role::Splitter)
            .aria_label("Resize styles")
            .h_full()
            .w(px(4.))
            .flex_shrink_0()
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(div().w(px(1.)).h_full().bg(t.border))
            .hover(move |s| s.bg(t.focus.opacity(0.4)))
            .focus_visible(move |s| s.bg(t.focus.opacity(0.4)))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, _| v.drag = true))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.keystroke.key == "enter" {
                    v.act(Action::Split, w, cx)
                }
            }))
    }
    /// The line whose condition or logpoint is being entered.
    pub fn breakpoint_prompt(&self) -> Option<u32> {
        let (_, req) = self.tools.prompt.as_ref()?;
        let open = self.menu == Some(Menu::Value) && req["cmd"] == "breakpoint";
        open.then(|| self.prompted_line(req))
    }
    pub fn input(&self, placeholder: &'static str, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        let t = self.theme;
        let field = self.field.clone();
        let sign = match self.menu {
            Some(Menu::Value | Menu::Declaration) => Icon::Pencil,
            _ => Icon::Search,
        };
        row()
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .px_2()
            .gap_1p5()
            .rounded(px(4.))
            .bg(t.surface)
            .border_1()
            .border_color(t.strong)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, w, cx| field.update(cx, |f, cx| f.focus(w, cx))),
            )
            .child(icon(sign).size(px(14.)).text_color(t.subtle))
            .child(div().flex_1().min_w_0().child(sk_elements::text_input(
                &self.field,
                TextInputOptions {
                    font_size: px(12.),
                    tab_index: Some(0),
                    placeholder: placeholder.into(),
                    text_color: t.text,
                    placeholder_color: t.subtle,
                    caret_color: t.accent,
                    selection_color: t.selected,
                    ..Default::default()
                },
                TextInputHandlers::with_change(std::rc::Rc::new(move |text, _, _, cx| {
                    let _ = view.update(cx, |v, cx| {
                        v.changed(text);
                        cx.notify()
                    });
                })),
                cx,
            )))
    }
    fn confirm_box(
        &self,
        frame: Stateful<Div>,
        confirm: &Confirm,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let may = self.may(confirm);
        let choices = confirm.req["cmd"] == "clear-data" && self.has("clear-data");
        frame
            .p_3()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(confirm.title.clone()),
            )
            .child(div().text_color(t.muted).child(confirm.body.clone()))
            .when(choices, |b| {
                b.child(column().children(SITE_DATA.map(|(key, name, body)| {
                    let on = confirm.req[key] == true;
                    self.clickable(SharedString::from(key), Action::ClearChoice(key), cx)
                        .role(Role::CheckBox)
                        .aria_label(name)
                        .aria_toggled(on.into())
                        .min_h(px(28.))
                        .px_1()
                        .gap_2()
                        .hover(move |s| s.bg(t.hover))
                        .child(
                            row()
                                .size(px(14.))
                                .flex_none()
                                .justify_center()
                                .rounded(px(3.))
                                .border_1()
                                .border_color(if on { t.accent } else { t.strong })
                                .when(on, |b| {
                                    b.bg(t.accent).child(
                                        icon(Icon::Check).size(px(10.)).text_color(t.on_accent),
                                    )
                                }),
                        )
                        .child(div().flex_none().child(name))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(t.subtle)
                                .child(body),
                        )
                })))
            })
            .child(
                row()
                    .justify_end()
                    .gap_2()
                    .child(self.button(
                        if may || choices { "Cancel" } else { "Close" },
                        Action::Escape,
                        cx,
                    ))
                    .when(may, |r| {
                        r.child(self.danger(confirm.button, Action::Accept, cx))
                    }),
            )
    }
    pub fn popover(&self, menu: Menu, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let choices = self.choices(cx);
        let viewport = w.viewport_size();
        let width = (f32::from(viewport.width) - 32.).min(match menu {
            Menu::Palette | Menu::Files | Menu::Value | Menu::Declaration => 480.,
            Menu::Confirm => 400.,
            Menu::Completion => 320.,
            _ => 280.,
        });
        let completion = menu == Menu::Completion;
        let item = px(26.);
        // The icon and key of each item of the context menu, and whether a line goes above it.
        let marks: Vec<(Icon, Option<&str>, bool)> = if menu == Menu::Context {
            let groups = self.context_groups().into_iter().enumerate();
            let marks = groups.flat_map(|(group, items)| {
                let items = items.into_iter().enumerate();
                items.map(move |(i, item)| (item.icon, item.key, group > 0 && i == 0))
            });
            marks.collect()
        } else {
            vec![]
        };
        let lines = px(9. * marks.iter().filter(|(.., line)| *line).count() as f32);
        let room = f32::from(viewport.height - lines) - 160.;
        let visible = (room / f32::from(item)).max(3.) as usize;
        let visible = if completion { visible.min(8) } else { visible };
        let left = match menu {
            Menu::Palette | Menu::Files | Menu::Value | Menu::Declaration | Menu::Confirm => {
                (viewport.width - px(width)) * 0.5
            }
            Menu::Completion => px(28.),
            Menu::Windows => (viewport.width - px(width) - px(200.)).max(px(16.)),
            _ => px(self.anchor.0).min(viewport.width - px(width) - px(8.)),
        };
        let at_line = self
            .breakpoint_prompt()
            .filter(|_| menu == Menu::Value)
            .and_then(|line| self.at_line(line, viewport));
        let mut menu_box = column()
            .id("popover")
            .absolute()
            .occlude()
            .bg(t.raised)
            .border_1()
            .border_color(t.border)
            .rounded(px(6.))
            .shadow_lg()
            .p_1()
            .w(px(width))
            .left(left)
            .when(completion, |b| b.bottom(px(self.input_height() + 4.)))
            .when(!completion, |b| {
                b.top(px(match menu {
                    Menu::Palette
                    | Menu::Files
                    | Menu::Value
                    | Menu::Declaration
                    | Menu::Confirm => 72.,
                    Menu::Windows => 34.,
                    _ => {
                        let height = item * visible.min(choices.len()) as f32 + lines + px(18.);
                        self.anchor.1.min(f32::from(viewport.height - height))
                    }
                }))
            })
            .when_some(at_line, |b, (left, width, place)| {
                let b = b.left(px(left)).w(px(width));
                match place {
                    Ok(top) => b.top(px(top)),
                    Err(bottom) => b.top_auto().bottom(px(bottom)),
                }
            })
            .on_mouse_down_out(cx.listener(|v, _, w, cx| v.act(Action::Escape, w, cx)));
        if menu == Menu::Confirm
            && let Some(confirm) = &self.tools.confirm
        {
            return self.confirm_box(menu_box, confirm, cx);
        }
        if menu == Menu::Value {
            return menu_box
                .p_3()
                .gap_3()
                .child(
                    row()
                        .gap_2()
                        .child(
                            div().font_weight(FontWeight::MEDIUM).child(
                                self.tools
                                    .prompt
                                    .as_ref()
                                    .map(|(title, _)| *title)
                                    .unwrap_or_default(),
                            ),
                        )
                        .children(self.breakpoint_prompt().map(|line| {
                            let line = format!("Line {line}");
                            div().ml_auto().text_color(self.theme.subtle).child(line)
                        })),
                )
                .child(row().child(self.input(
                    if self.breakpoint_prompt().is_some() {
                        "A JavaScript expression"
                    } else {
                        "Enter value"
                    },
                    cx,
                )))
                .child(
                    row()
                        .justify_end()
                        .gap_2()
                        .child(self.button("Cancel", Action::Escape, cx))
                        .child(self.primary("Apply", Action::Submit, cx)),
                );
        }
        if matches!(menu, Menu::Palette | Menu::Files | Menu::Declaration) {
            menu_box = menu_box.child(row().p_1().pb_2().child(self.input(
                match menu {
                    Menu::Palette => "Type a command",
                    Menu::Files => "Open a file by name",
                    _ => "property: value",
                },
                cx,
            )));
        }
        let start = (self.cursor + 1).saturating_sub(visible);
        let shortcuts = |name: &str| -> Option<&'static str> {
            Some(match name {
                "Elements" => "Ctrl+1",
                "Console" => "Ctrl+2",
                "Network" => "Ctrl+3",
                "Performance" => "Ctrl+4",
                "Memory" => "Ctrl+5",
                "Application" => "Ctrl+6",
                "Components" => "Ctrl+7",
                "Issues" => "Ctrl+8",
                "Sources" => "Ctrl+9",
                "Open file" => "Ctrl+P",
                "Undo edit" => "Ctrl+Z",
                "Pick element" => "Ctrl+Shift+C",
                "Toggle console" => "Ctrl+`",
                "Clear console" => "Ctrl+L",
                "Search" => "Ctrl+F",
                _ => return None,
            })
        };
        let kinds = self.completion.as_ref().map(|c| c.items.len()).unwrap_or(0);
        menu_box
            .child(
                column()
                    .id("choices")
                    .max_h(item * (visible as f32) + lines)
                    .overflow_y_scroll()
                    .children(choices.into_iter().enumerate().skip(start).flat_map(
                        |(i, label)| {
                            let mark = marks.get(i).copied();
                            let line = mark.is_some_and(|(.., line)| line) && i > start;
                            let line = line.then(|| div().h(px(1.)).my_1().bg(t.border));
                            let key = if menu == Menu::Palette {
                                shortcuts(&label)
                            } else {
                                mark.and_then(|(_, key, _)| key)
                            };
                            let current = i == self.cursor;
                            let choice = self
                                .clickable(
                                    SharedString::from(format!("choice-{i}-{label}")),
                                    Action::Choose(i),
                                    cx,
                                )
                                .aria_label(SharedString::from(label.clone()))
                                .h(item)
                                .px_2()
                                .gap_2()
                                .when(completion, |b| b.font_family(t.mono))
                                .when(current, |b| b.bg(t.selected))
                                .hover(move |s| s.bg(if current { t.selected } else { t.hover }))
                                .when(menu == Menu::Windows, |b| {
                                    b.child(icon(Icon::Window).size(px(14.)).text_color(t.muted))
                                })
                                .children(mark.map(|(mark, ..)| {
                                    let set = mark == Icon::Record;
                                    let color = if set { t.error } else { t.muted };
                                    icon(mark).size(px(14.)).text_color(color)
                                }))
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .when_some(key, |b, key| b.child(keys(key, t)));
                            let line = line.map(IntoElement::into_any_element);
                            line.into_iter().chain([choice.into_any_element()])
                        },
                    )),
            )
            .when(completion && kinds > 0, |b| {
                b.child(
                    row()
                        .mt_1()
                        .pt_1()
                        .px_2()
                        .gap_3()
                        .border_t_1()
                        .border_color(t.border)
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .child("↑↓ to navigate")
                        .child("Tab or Enter to insert")
                        .child("Esc to close"),
                )
            })
    }
}
