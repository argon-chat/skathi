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
                let winners = self
                    .rules
                    .as_ref()
                    .map(|r| model::winners(r, self.styles.as_ref()))
                    .unwrap_or_default();
                if let Some(styles) = &self.styles
                    && !styles.inline.is_empty()
                {
                    let mut group = div()
                        .py_1()
                        .px_2()
                        .border_b_1()
                        .border_color(t.border)
                        .child(div().text_color(t.tag).child("element.style {"));
                    for (i, d) in styles.inline.iter().enumerate() {
                        let lost = self.rules.is_some() && !winners.contains(&(u32::MAX, i));
                        let value = format!(
                            "{}: {}{}",
                            d.property,
                            d.value,
                            if d.important { " !important" } else { "" }
                        );
                        group = group.child(
                            row().child(
                                self.button(format!("{value};"), Action::Edit(value), cx)
                                    .text_color(t.value)
                                    .when(lost, |b| b.text_color(t.muted).line_through()),
                            ),
                        );
                    }
                    content = content.child(group.child("}"));
                }
                if let Some(rules) = &self.rules {
                    let custom_only = |rule: &sk_devtools_proto::reply::Rule| {
                        !rule.declarations.is_empty()
                            && rule
                                .declarations
                                .iter()
                                .all(|d| d.property.starts_with("--"))
                    };
                    let names = rules
                        .rules
                        .iter()
                        .filter(|r| custom_only(r))
                        .flat_map(|r| r.declarations.iter().map(|d| &d.property))
                        .collect::<HashSet<_>>();
                    let mut folded = false;
                    for rule in rules.rules.iter().rev() {
                        let custom = custom_only(rule);
                        let open = self.selected.is_some_and(|id| self.folds.contains(&id));
                        let mut group = div()
                            .id(("rule", rule.order))
                            .py_1()
                            .px_2()
                            .border_b_1()
                            .border_color(t.border);
                        let mut sources = vec![];
                        if rule.selector.contains("[data-v-") {
                            sources.push("Scoped SFC".to_owned())
                        }
                        if let Some(layer) = &rule.layer {
                            sources.push(format!("@layer {layer}"))
                        }
                        if let Some(media) = &rule.media {
                            sources.push(format!("@media {media}"))
                        }
                        if custom {
                            if !folded {
                                content = content.child(
                                    row().border_b_1().border_color(t.border).py_1().child(
                                        self.button(
                                            format!(
                                                "{} {} custom properties",
                                                if open { "▾" } else { "▸" },
                                                names.len()
                                            ),
                                            Action::Fold(rules.id),
                                            cx,
                                        )
                                        .text_color(t.muted),
                                    ),
                                );
                                folded = true;
                            }
                            if !open || rule.declarations.iter().all(|d| d.value.trim().is_empty())
                            {
                                continue;
                            }
                        }
                        if !sources.is_empty() {
                            group = group.child(
                                div()
                                    .font_family(t.ui)
                                    .text_size(px(12.))
                                    .text_color(t.muted)
                                    .child(sources.join("  ·  ")),
                            )
                        }
                        group = group.child(
                            div()
                                .text_color(t.tag)
                                .child(format!("{} {{", rule.selector)),
                        );
                        for (i, d) in rule.declarations.iter().enumerate() {
                            if custom && d.value.trim().is_empty() {
                                continue;
                            }
                            let value = format!(
                                "{}: {}{}",
                                d.property,
                                d.value,
                                if d.important { " !important" } else { "" }
                            );
                            let lost = d.disabled
                                || (model::active(rule, self.styles.as_ref())
                                    && !winners.contains(&(rule.order, i)));
                            group = group.child(
                                row()
                                    .group("decl")
                                    .id(("declaration", i))
                                    .gap_1()
                                    .child(
                                        self.button(
                                            if d.disabled { "" } else { "✓" },
                                            Action::Toggle(rule.order, i),
                                            cx,
                                        )
                                        .role(Role::CheckBox)
                                        .aria_toggled((!d.disabled).into())
                                        .aria_label(format!("Toggle {}", d.property))
                                        .px_0()
                                        .size(px(13.))
                                        .border_1()
                                        .rounded_sm()
                                        .border_color(t.muted)
                                        .text_color(t.muted)
                                        .text_size(px(10.))
                                        .when(
                                            !d.disabled,
                                            |b| {
                                                b.opacity(0.).group_hover("decl", |s| s.opacity(1.))
                                            },
                                        ),
                                    )
                                    .child(
                                        self.button(format!("{value};"), Action::Edit(value), cx)
                                            .px_1()
                                            .text_color(t.value)
                                            .when(lost, |b| b.text_color(t.muted).line_through()),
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
    fn titlebar(&self, _w: &Window, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let window = self
            .model
            .windows
            .iter()
            .flat_map(|ws| &ws.windows)
            .find(|win| Some(win.id) == self.window)
            .map(|win| {
                format!(
                    "{}  ▾",
                    if win.title.is_empty() {
                        &win.kind
                    } else {
                        &win.title
                    }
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
                self.tip(
                    self.button(window, Action::Menu(Menu::Windows), cx),
                    format!("Window {}", self.window.unwrap_or_default()),
                )
                .max_w(px(240.))
                .overflow_hidden(),
            )
            .child(self.tip(
                self.button("•••", Action::Menu(Menu::Palette), cx),
                "Command palette",
            ));
        #[cfg(windows)]
        {
            let zoom = _w.is_maximized();
            let active = _w.is_window_active();
            let mut controls = row().h_full();
            for (name, glyph, area, action) in [
                ("Minimize", "\u{e921}", WindowControlArea::Min, Action::Min),
                if zoom {
                    ("Restore", "\u{e923}", WindowControlArea::Max, Action::Max)
                } else {
                    ("Maximize", "\u{e922}", WindowControlArea::Max, Action::Max)
                },
                ("Close", "\u{e8bb}", WindowControlArea::Close, Action::Close),
            ] {
                let close = name == "Close";
                controls = controls.child(
                    self.button(glyph, action, cx)
                        .aria_label(name)
                        .w(px(46.))
                        .h_full()
                        .font_family(t.icons)
                        .text_size(px(10.))
                        .line_height(px(10.))
                        .text_color(if active { t.text } else { t.text.opacity(0.48) })
                        .hover(move |s| {
                            if close {
                                s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                            } else {
                                s.bg(t.text.opacity(0.07))
                            }
                        })
                        .active(move |s| {
                            if close {
                                s.bg(rgb(0xa52216)).text_color(rgb(0xffffff))
                            } else {
                                s.bg(t.text.opacity(0.14))
                            }
                        })
                        .window_control_area(area),
                );
            }
            bar = bar.child(controls);
        }
        #[cfg(not(windows))]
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
                if let Some(slider) = &v.tools.slider {
                    v.send_tool(slider.update(f32::from(event.position.x)));
                }
                if let Some((i, start, width)) = v.tools.resize {
                    v.tools.widths[i] =
                        (width + f32::from(event.position.x) - start).clamp(54., 720.);
                    cx.notify();
                }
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
                    v.tools.resize = None;
                    v.tools.slider = None;
                    v.drag = false;
                    v.selection.dragging = false
                }),
            )
            .child(self.titlebar(w, cx));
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
                .when(self.panel < 3, |r| {
                    r.child(self.tip(self.button("Find", Action::Search, cx), "Find in panel"))
                })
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
        if self.search
            && !matches!(
                self.menu,
                Some(Menu::Palette | Menu::Declaration | Menu::Value)
            )
        {
            main = main.child(
                row()
                    .px_2()
                    .h(t.row + px(8.))
                    .gap_2()
                    .child(self.input(
                        if self.panel == 1 {
                            "Filter console"
                        } else if self.panel == 2 {
                            "Filter URLs"
                        } else {
                            "Find text, selector or node id"
                        },
                        cx,
                    ))
                    .child(format!(
                        "{} matches",
                        if self.panel == 1 {
                            self.lines().len()
                        } else if self.panel == 2 {
                            self.network_rows().len()
                        } else {
                            self.matches.len()
                        }
                    ))
                    .child(self.button("×", Action::Escape, cx)),
            )
        }
        if self.panel > 1
            && let Some(message) = &self.errors[self.panel]
        {
            main = main.child(
                row()
                    .px_2()
                    .text_color(t.error)
                    .bg(t.error.opacity(0.08))
                    .child(div().flex_1().child(message.clone()))
                    .child(self.button("Retry", Action::Refresh, cx)),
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
            2 => self.network(cx),
            3 => self.performance(cx),
            4 => self.memory(cx),
            _ => self.application(cx),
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
