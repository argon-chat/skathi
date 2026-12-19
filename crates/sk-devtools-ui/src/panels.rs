use super::*;

impl Inspector {
    fn details_pane(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let mut content = div().font_family(t.mono);
        match self.side {
            0 => {
                content = content.child(
                    row().px_1().child(
                        self.button("+ Add declaration", Action::Edit(String::new()), cx)
                            .text_color(t.accent),
                    ),
                );
                if let Some(styles) = &self.styles
                    && !styles.inline.is_empty()
                {
                    let mut group = div()
                        .py_1()
                        .px_2()
                        .border_b_1()
                        .border_color(t.border)
                        .child(div().text_color(t.tag).child("element.style {"));
                    for d in &styles.inline {
                        let value = format!("{}: {}", d.property, d.value);
                        group = group.child(
                            row().child(
                                self.button(
                                    format!(
                                        "{}{};",
                                        value,
                                        if d.important { " !important" } else { "" }
                                    ),
                                    Action::Edit(value),
                                    cx,
                                )
                                .text_color(t.value),
                            ),
                        );
                    }
                    content = content.child(group.child("}"));
                }
                if let Some(rules) = &self.rules {
                    for rule in rules.rules.iter().rev() {
                        let mut group = div()
                            .id(("rule", rule.order))
                            .py_1()
                            .px_2()
                            .border_b_1()
                            .border_color(t.border)
                            .child(
                                div()
                                    .text_color(t.tag)
                                    .child(format!("{} {{", rule.selector)),
                            );
                        for (i, d) in rule.declarations.iter().enumerate() {
                            let value = format!("{}: {}", d.property, d.value);
                            group = group.child(
                                row()
                                    .id(("declaration", i))
                                    .child(
                                        self.toggle(
                                            if d.disabled { "□" } else { "✓" },
                                            !d.disabled,
                                            Action::Toggle(rule.order, i),
                                            cx,
                                        )
                                        .aria_label(format!("Toggle {}", d.property)),
                                    )
                                    .child(
                                        self.button(
                                            format!(
                                                "{}{};",
                                                value,
                                                if d.important { " !important" } else { "" }
                                            ),
                                            Action::Edit(value),
                                            cx,
                                        )
                                        .text_color(if d.disabled { t.muted } else { t.value }),
                                    ),
                            );
                        }
                        content = content.child(group.child("}"));
                    }
                    if rules.rules.is_empty() {
                        content = content
                            .child(div().px_2().text_color(t.muted).child("No matching rules"))
                    }
                    if let Some(note) = &rules.note {
                        content = content.child(note.clone())
                    }
                }
            }
            1 => {
                if let Some(styles) = &self.styles {
                    if !styles.css.is_empty() {
                        for (name, value) in &styles.css {
                            content = content.child(
                                row()
                                    .px_2()
                                    .gap_2()
                                    .child(div().text_color(t.tag).child(format!("{name}:")))
                                    .child(div().text_color(t.value).child(value.clone())),
                            );
                        }
                    } else {
                        for (bucket, lines) in &styles.computed {
                            content = content
                                .child(
                                    div()
                                        .px_2()
                                        .bg(t.bar)
                                        .text_color(t.tag)
                                        .child(bucket.clone()),
                                )
                                .child(div().px_2().child(lines.join("\n")))
                        }
                    }
                }
            }
            _ => {
                if let Some(styles) = &self.styles
                    && let Some(b) = styles
                        .bounds
                        .as_ref()
                        .or_else(|| find(self.root()?, self.selected?)?.bounds.as_ref())
                {
                    let mut diagram = div()
                        .p_2()
                        .bg(t.selection)
                        .text_color(t.accent)
                        .child(format!("{:.1} × {:.1}", b.w, b.h));
                    for part in ["padding", "border", "margin"] {
                        let edges = ["top", "right", "bottom", "left"].map(|edge| {
                            let key = if part == "border" {
                                format!("border-{edge}-width")
                            } else {
                                format!("{part}-{edge}")
                            };
                            styles.css.get(&key).map_or("–", String::as_str)
                        });
                        diagram = div()
                            .p_2()
                            .border_1()
                            .border_color(t.border)
                            .child(format!("{part}  {}", edges.join("  ")))
                            .child(diagram);
                    }
                    content = content.child(
                        div()
                            .p_2()
                            .child(format!("x {:.1}   y {:.1}", b.x, b.y))
                            .child(diagram),
                    );
                }
            }
        }
        column()
            .w(relative(self.split))
            .min_w(px(188.))
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .id("side-tabs")
                    .bg(t.bar)
                    .overflow_x_scroll()
                    .child(self.tabs(true, cx)),
            )
            .when_some(self.errors[0].clone(), |r, e| {
                r.child(div().px_2().text_color(t.error).child(e))
            })
            .child(self.scroll("styles", &self.style_scroll, content.id("styles")))
    }
    fn titlebar(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let window = self
            .model
            .windows
            .iter()
            .flat_map(|ws| &ws.windows)
            .find(|win| Some(win.id) == self.window)
            .map(|win| {
                format!(
                    "{}  ·  {}  ▾",
                    if win.title.is_empty() {
                        &win.kind
                    } else {
                        &win.title
                    },
                    win.id
                )
            })
            .unwrap_or_else(|| "Connecting…".into());
        let mut bar = row()
            .h(px(36.))
            .gap_2()
            .pl(px(if cfg!(target_os = "macos") { 84. } else { 12. }))
            .bg(t.bar.opacity(0.9))
            .child(
                row()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |e, w, _| {
                        if e.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(TITLE)),
            )
            .child(
                self.button(window, Action::Menu(Menu::Windows), cx)
                    .max_w(px(240.))
                    .overflow_hidden(),
            )
            .child(self.tip(
                self.button("•••", Action::Menu(Menu::Palette), cx),
                "Command palette",
            ));
        if !cfg!(target_os = "macos") {
            for (name, label, area, action) in [
                ("Minimize", "−", WindowControlArea::Min, Action::Min),
                ("Maximize", "□", WindowControlArea::Max, Action::Max),
                ("Close", "×", WindowControlArea::Close, Action::Close),
            ] {
                bar = bar.child(
                    self.button(label, action, cx)
                        .aria_label(name)
                        .w(px(32.))
                        .h_full()
                        .window_control_area(area),
                )
            }
        }
        bar
    }
}
impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sk_elements::scrollbar::reset_frame();
        self.frames += 1;
        let dark = self.pin.unwrap_or_else(|| system_dark(w));
        let contrast = (self.hooks.contrast)();
        if self.theme.dark != dark || contrast != self.contrast {
            self.theme = Theme::new(dark, contrast, cx);
            self.contrast = contrast
        }
        if self.root().is_some() && !self.painted && self.panel == 0 {
            self.painted = true;
            let mark = self.hooks.mark;
            w.defer(cx, move |_, _| mark("treePaint"));
        }
        let t = self.theme;
        let mut shell = column()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .text_size(px(13.))
            .font_family(t.ui)
            .line_height(t.row)
            .text_color(t.text)
            .capture_key_down(cx.listener(|v, event: &KeyDownEvent, w, cx| {
                let k = &event.keystroke;
                let ctrl = k.modifiers.control || k.modifiers.platform;
                let key = format!(
                    "{}{}{}",
                    if ctrl { "ctrl+" } else { "" },
                    if k.modifiers.shift { "shift+" } else { "" },
                    k.key.to_lowercase()
                );
                if v.key(&key, w, cx) {
                    cx.stop_propagation();
                    w.prevent_default()
                }
            }))
            .on_mouse_move(cx.listener(|v, event: &MouseMoveEvent, w, cx| {
                if v.drag {
                    v.split = (1.
                        - f32::from(event.position.x) / f32::from(w.viewport_size().width))
                    .clamp(0.22, 0.68);
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, _| {
                    v.drag = false;
                    v.selection.dragging = false
                }),
            )
            .child(self.titlebar(cx));
        if self.disabled {
            return shell.child(
                fill()
                    .bg(t.surface)
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child("Devtools were turned off in the app.")
                    .child(self.button("Close", Action::Close, cx).bg(t.selection)),
            );
        }
        let mut main = fill().bg(t.surface).child(
            row()
                .bg(t.bar)
                .border_y_1()
                .border_color(t.border)
                .child(self.tip(
                    self.toggle("⌖", self.picking, Action::Pick, cx),
                    "Pick an element",
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .id("panel-tabs")
                        .overflow_x_scroll()
                        .child(self.tabs(false, cx)),
                )
                .child(self.tip(self.button("Find", Action::Search, cx), "Find in panel"))
                .child(
                    self.toggle("›_", self.drawer, Action::Drawer, cx)
                        .aria_label("Toggle console"),
                )
                .when(self.version == 1, |b| {
                    b.child(self.button("Refresh", Action::Refresh, cx))
                }),
        );
        if let Some(reason) = &self.offline {
            main = main.child(
                row()
                    .px_2()
                    .bg(t.bar)
                    .text_color(t.warn)
                    .child(format!("Lost connection · {reason}"))
                    .child(self.button("Reconnect", Action::Reconnect, cx)),
            )
        }
        if self.search && !matches!(self.menu, Some(Menu::Palette | Menu::Declaration)) {
            main = main.child(
                row()
                    .px_2()
                    .h(t.row + px(8.))
                    .gap_2()
                    .child(self.input(
                        if self.panel == 1 {
                            "Filter console"
                        } else {
                            "Find text, selector or node id"
                        },
                        cx,
                    ))
                    .child(format!(
                        "{} matches",
                        if self.panel == 1 {
                            self.lines().len()
                        } else {
                            self.matches.len()
                        }
                    ))
                    .child(self.button("×", Action::Escape, cx)),
            )
        }
        main = main.child(match self.panel {
            0 => row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.tree(cx))
                .child(self.splitter(cx))
                .child(self.details_pane(cx)),
            1 => self.console(cx),
            i => fill()
                .items_center()
                .justify_center()
                .text_color(t.muted)
                .child(format!("{} is not available yet", PANELS[i])),
        });
        if self.drawer && self.panel != 1 {
            main = main.child(
                column()
                    .h(relative(0.36))
                    .flex_shrink_0()
                    .child(self.console(cx)),
            )
        }
        shell = shell.child(main);
        if let Some(menu) = self.menu {
            shell = shell.child(self.popover(menu, w, cx))
        }
        shell
    }
}
