use super::*;
use sk_elements::{Scrollbar, ScrollbarStyle, TextInputHandlers, TextInputOptions};
mod console;
mod tree;
pub use console::*;

pub fn row() -> Div {
    div().flex().flex_row().items_center().flex_shrink_0()
}
pub fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub fn fill() -> Div {
    column().flex_1().overflow_hidden()
}

struct Tip(String, Theme);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_sm()
            .bg(self.1.bar)
            .border_1()
            .border_color(self.1.border)
            .text_color(self.1.text)
            .text_size(px(12.))
            .px_2()
            .py_1()
            .child(self.0.clone())
    }
}
impl Inspector {
    pub fn button(
        &self,
        label: impl Into<SharedString>,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let label = label.into();
        let id = SharedString::from(format!("{action:?}-{label}"));
        let key_action = action.clone();
        let caption = cfg!(windows) && matches!(action, Action::Min | Action::Max | Action::Close);

        row()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .tab_index(0)
            .cursor_pointer()
            .h(t.row)
            .px_2()
            .justify_center()
            .when(!caption, |b| b.hover(move |s| s.bg(t.selection)))
            .focus_visible(move |s| s.bg(t.selection).text_color(t.focus).opacity(1.))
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
            .child(label)
    }
    pub fn tip(&self, button: Stateful<Div>, text: impl Into<String>) -> Stateful<Div> {
        let t = self.theme;
        let text = text.into();
        button.tooltip(move |_, cx| cx.new(|_| Tip(text.clone(), t)).into())
    }
    pub fn toggle(
        &self,
        label: &str,
        active: bool,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.button(label.to_owned(), action, cx)
            .role(Role::CheckBox)
            .aria_toggled(active.into())
            .when(active, |b| {
                b.bg(self.theme.selection).text_color(self.theme.accent)
            })
    }
    pub fn tabs(&self, side: bool, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let (names, current) = if side {
            (SIDES, self.side)
        } else {
            (PANELS, self.panel)
        };
        row().child(
            row()
                .id(if side {
                    "side-tab-list"
                } else {
                    "panel-tab-list"
                })
                .role(Role::TabList)
                .children(names.iter().enumerate().map(|(i, name)| {
                    self.button(
                        *name,
                        if side {
                            Action::Side(i)
                        } else {
                            Action::Panel(i)
                        },
                        cx,
                    )
                    .role(Role::Tab)
                    .aria_selected(i == current)
                    .h(t.row + px(8.))
                    .border_b_2()
                    .border_color(if current == i { t.accent } else { t.bar })
                    .text_color(if current == i { t.accent } else { t.muted })
                })),
        )
    }
    pub fn scroll(&self, name: &'static str, handle: &ScrollHandle, content: Stateful<Div>) -> Div {
        let style = ScrollbarStyle::from_text_color(self.theme.muted).thin();
        fill()
            .relative()
            .child(
                content
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(handle),
            )
            .child(Scrollbar::new(
                SharedString::from(format!("scroll-{name}")),
                handle.clone(),
                style,
            ))
    }
    pub fn splitter(&self, cx: &Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id("splitter")
            .tab_index(0)
            .role(Role::Splitter)
            .aria_label("Resize styles")
            .h_full()
            .w(px(5.))
            .flex_shrink_0()
            .border_l_1()
            .border_color(t.border)
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |s| s.bg(t.focus))
            .focus_visible(move |s| s.bg(t.focus))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, _| v.drag = true))
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.keystroke.key == "enter" {
                    v.act(Action::Split, w, cx)
                }
            }))
    }
    pub fn input(&self, placeholder: &'static str, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        let t = self.theme;
        row()
            .flex_1()
            .min_w_0()
            .px_1()
            .bg(t.surface)
            .border_1()
            .border_color(t.focus)
            .child(sk_elements::text_input(
                &self.field,
                TextInputOptions {
                    font_size: px(13.),
                    tab_index: Some(0),
                    placeholder: placeholder.into(),
                    text_color: t.text,
                    placeholder_color: t.muted,
                    caret_color: t.accent,
                    selection_color: t.selection,
                    ..Default::default()
                },
                TextInputHandlers::with_change(std::rc::Rc::new(move |text, _, _, cx| {
                    let _ = view.update(cx, |v, cx| {
                        v.changed(text);
                        cx.notify()
                    });
                })),
                cx,
            ))
    }
    pub fn popover(&self, menu: Menu, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let choices = self.choices(cx);
        let width = (f32::from(w.viewport_size().width) - 32.).min(430.);
        let completion = menu == Menu::Completion;
        let mut menu_box = column()
            .id("popover")
            .absolute()
            .occlude()
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .rounded_md()
            .shadow_lg()
            .p_1()
            .w(px(width))
            .left((w.viewport_size().width - px(width)) * 0.5)
            .when(completion, |b| b.bottom(px(48.)))
            .when(!completion, |b| b.top(px(38.)))
            .on_mouse_down_out(cx.listener(|v, _, w, cx| v.act(Action::Escape, w, cx)));
        if menu == Menu::Value {
            return menu_box
                .p_3()
                .gap_2()
                .child(
                    self.tools
                        .prompt
                        .as_ref()
                        .map(|(title, _)| *title)
                        .unwrap_or_default(),
                )
                .child(row().h(px(32.)).child(self.input("Enter value", cx)))
                .child(
                    row()
                        .justify_end()
                        .child(self.button("Cancel", Action::Escape, cx))
                        .child(self.button("Apply", Action::Submit, cx).bg(t.selection)),
                );
        }
        if matches!(menu, Menu::Palette | Menu::Declaration) {
            menu_box = menu_box.child(row().h(px(30.)).child(self.input(
                if menu == Menu::Palette {
                    "Type a command"
                } else {
                    "property: value"
                },
                cx,
            )));
        }
        let visible = ((f32::from(w.viewport_size().height) - 120.) / f32::from(t.row)) as usize;
        let start = (self.cursor + 1).saturating_sub(visible);
        menu_box.child(
            column()
                .id("choices")
                .max_h(t.row * (visible as f32))
                .overflow_y_scroll()
                .children(
                    choices
                        .into_iter()
                        .enumerate()
                        .skip(start)
                        .map(|(i, item)| {
                            self.button(item, Action::Choose(i), cx)
                                .justify_start()
                                .when(i == self.cursor, |b| b.bg(t.selection))
                        }),
                ),
        )
    }
}
