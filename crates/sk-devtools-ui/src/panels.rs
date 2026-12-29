use super::*;
use sk_devtools_proto::reply::{Declaration, Rule};

pub const SIDE_AREAS: [&str; 4] = ["styles", "computed", "box-model", "listeners"];

impl Inspector {
    fn declaration(
        &self,
        id: (u32, usize),
        d: &Declaration,
        lost: bool,
        toggle: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let value = format!(
            "{}: {}{}",
            d.property,
            d.value,
            if d.important { " !important" } else { "" }
        );
        let (order, i) = id;
        let mut line = row()
            .id(SharedString::from(format!("decl-{order}-{i}")))
            .group("decl")
            .h(px(20.))
            .pl(px(4.))
            .pr_2()
            .gap_1()
            .rounded(px(3.))
            .hover(move |s| s.bg(t.hover));
        line = line.child(if toggle {
            self.clickable(
                SharedString::from(format!("toggle-{order}-{i}")),
                Action::Toggle(order, i),
                cx,
            )
            .role(Role::CheckBox)
            .aria_toggled((!d.disabled).into())
            .aria_label(SharedString::from(format!("Toggle {}", d.property)))
            .size(px(14.))
            .flex_none()
            .justify_center()
            .rounded(px(3.))
            .border_color(t.strong)
            .when(!d.disabled, |b| {
                b.bg(t.accent)
                    .border_color(t.accent)
                    .text_color(t.on_accent)
                    .child(icon(Icon::Check).size(px(11.)))
                    .opacity(0.)
                    .group_hover("decl", |s| s.opacity(1.))
            })
            .into_any_element()
        } else {
            div().size(px(14.)).flex_none().into_any_element()
        });
        let edit = self.tip(
            self.clickable(
                SharedString::from(format!("edit-{order}-{i}")),
                Action::Edit(value.clone()),
                cx,
            )
            .aria_label(SharedString::from(value.clone()))
            .flex_1()
            .min_w_0()
            .rounded(px(2.))
            .when(lost, |b| b.line_through())
            .child(
                div()
                    .text_color(if lost { t.subtle } else { t.property })
                    .child(self.selectable(d.property.clone()).on_button()),
            )
            .child(
                div()
                    .text_color(t.subtle)
                    .child(self.selectable(": ").on_button()),
            )
            .child(
                div()
                    .truncate()
                    .text_color(if lost { t.subtle } else { t.text })
                    .child(
                        self.selectable(format!(
                            "{}{}",
                            d.value,
                            if d.important { " !important" } else { "" }
                        ))
                        .on_button(),
                    ),
            )
            .child(
                div()
                    .text_color(t.subtle)
                    .child(self.selectable(";").on_button()),
            ),
            if lost {
                "Overridden · click to edit"
            } else {
                "Click to edit"
            },
        );
        line.child(edit)
    }
    fn bar_toggle(
        &self,
        label: &'static str,
        on: bool,
        cls: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.clickable(
            SharedString::from(format!("bar-{label}")),
            Action::Editing(editing::EditOp::Bar(cls)),
            cx,
        )
        .role(Role::CheckBox)
        .aria_toggled(on.into())
        .aria_label(label)
        .h(px(24.))
        .px(px(6.))
        .font_family(t.mono)
        .text_size(px(11.))
        .text_color(if on { t.accent } else { t.muted })
        .when(on, |b| b.bg(t.selection))
        .when(!on, |b| b.hover(move |s| s.bg(t.hover).text_color(t.text)))
        .child(label)
    }
    fn rule_card(&self, header: Div, body: Vec<Stateful<Div>>) -> Div {
        let t = self.theme;
        column()
            .flex_shrink_0()
            .px_2()
            .py(px(6.))
            .border_b_1()
            .border_color(t.border)
            .child(header)
            .child(column().children(body))
            .child(
                div()
                    .pl(px(4.))
                    .text_color(t.subtle)
                    .child(self.selectable("}")),
            )
    }
    fn matches_filter(&self, d: &Declaration) -> bool {
        self.style_needle.is_empty()
            || d.property.to_lowercase().contains(&self.style_needle)
            || d.value.to_lowercase().contains(&self.style_needle)
    }
    fn styles_tab(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut content = column().font_family(t.mono).text_size(px(12.));
        let winners = self
            .rules
            .as_ref()
            .map(|r| model::winners(r, self.styles.as_ref(), self.forced_here()))
            .unwrap_or_default();
        let inline: Vec<_> = self
            .styles
            .iter()
            .flat_map(|s| s.inline.iter().enumerate())
            .filter(|(_, d)| self.matches_filter(d))
            .map(|(i, d)| {
                let lost = self.rules.is_some() && !winners.contains(&(u32::MAX, i));
                self.declaration((u32::MAX, i), d, lost, false, cx)
            })
            .collect();
        if self.style_node().is_some() {
            content = content.child(
                self.rule_card(
                    row()
                        .h(px(20.))
                        .gap_1()
                        .child(
                            div()
                                .text_color(t.text)
                                .child(self.selectable("element.style")),
                        )
                        .child(div().text_color(t.subtle).child(self.selectable("{")))
                        .child(div().flex_1())
                        .child(
                            self.tip(
                                self.icon_button(
                                    Icon::Plus,
                                    "Add declaration",
                                    Action::Edit(String::new()),
                                    cx,
                                )
                                .size(px(20.)),
                                "Add declaration",
                            ),
                        ),
                    inline,
                ),
            );
        }
        let Some(rules) = &self.rules else {
            return content;
        };
        let custom_only = |rule: &Rule| {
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
        let open = self.selected.is_some_and(|id| self.folds.contains(&id));
        let mut folded = false;
        let mut shown = 0;
        for rule in rules.rules.iter().rev() {
            let custom = custom_only(rule);
            if custom {
                if !folded && self.style_needle.is_empty() {
                    content = content.child(
                        row()
                            .px_2()
                            .py_1()
                            .border_b_1()
                            .border_color(t.border)
                            .child(
                                self.clickable(
                                    SharedString::from("custom-props"),
                                    Action::Fold(rules.id),
                                    cx,
                                )
                                .h(px(20.))
                                .px_1()
                                .gap_1()
                                .font_family(t.ui)
                                .text_color(t.muted)
                                .child(
                                    icon(if open {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    })
                                    .size(px(12.)),
                                )
                                .child(format!("{} custom properties", names.len())),
                            ),
                    );
                    folded = true;
                }
                if (!open && self.style_needle.is_empty())
                    || rule.declarations.iter().all(|d| d.value.trim().is_empty())
                {
                    continue;
                }
            }
            let selector_hit = !self.style_needle.is_empty()
                && rule.selector.to_lowercase().contains(&self.style_needle);
            let body: Vec<_> = rule
                .declarations
                .iter()
                .enumerate()
                .filter(|(_, d)| !(custom && d.value.trim().is_empty()))
                .filter(|(_, d)| selector_hit || self.matches_filter(d))
                .map(|(i, d)| {
                    let lost = d.disabled
                        || (model::active(rule, self.styles.as_ref(), self.forced_here())
                            && !winners.contains(&(rule.order, i)));
                    self.declaration((rule.order, i), d, lost, true, cx)
                })
                .collect();
            if body.is_empty() && !self.style_needle.is_empty() {
                continue;
            }
            shown += 1;
            let mut sources = vec![];
            if rule.selector.contains("[data-v-") {
                sources.push("scoped".to_owned())
            }
            if let Some(layer) = &rule.layer {
                sources.push(format!("@layer {layer}"))
            }
            if let Some(media) = &rule.media {
                sources.push(format!("@media {media}"))
            }
            if rule.state != "base" {
                sources.push(format!(":{}", rule.state))
            }
            if let Some(pseudo) = &rule.pseudo {
                sources.push(pseudo.clone())
            }
            let header = row()
                .min_h(px(20.))
                .gap_1()
                .items_start()
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .child(
                            div()
                                .text_color(t.text)
                                .child(self.selectable(format!("{} ", rule.selector))),
                        )
                        .child(div().text_color(t.subtle).child(self.selectable("{"))),
                )
                .children(sources.into_iter().map(|s| {
                    div()
                        .flex_none()
                        .font_family(t.ui)
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .child(s)
                }));
            content = content.child(self.rule_card(header, body));
        }
        if rules.rules.is_empty() || (shown == 0 && !self.style_needle.is_empty()) {
            content = content.child(div().p_3().font_family(t.ui).text_color(t.muted).child(
                if self.style_needle.is_empty() {
                    "No matching rules"
                } else {
                    "No declarations match the filter"
                },
            ))
        }
        if let Some(note) = &rules.note {
            content = content.child(
                div()
                    .p_3()
                    .font_family(t.ui)
                    .text_color(t.muted)
                    .child(note.clone()),
            )
        }
        content
    }
    fn computed_tab(&self) -> Div {
        let t = self.theme;
        let mut content = column().font_family(t.mono).text_size(px(12.)).py_1();
        let Some(styles) = &self.styles else {
            return content;
        };
        if !styles.css.is_empty() {
            for (name, value) in styles.css.iter().filter(|(k, v)| {
                self.style_needle.is_empty()
                    || k.contains(&self.style_needle)
                    || v.to_lowercase().contains(&self.style_needle)
            }) {
                content = content.child(
                    row()
                        .h(px(20.))
                        .px_3()
                        .hover(|s| s.bg(t.hover))
                        .child(
                            div()
                                .text_color(t.property)
                                .child(self.selectable(name.clone())),
                        )
                        .child(div().text_color(t.subtle).child(self.selectable(": ")))
                        .child(
                            div()
                                .truncate()
                                .text_color(t.text)
                                .child(self.selectable(value.clone())),
                        ),
                );
            }
        } else {
            for (bucket, lines) in &styles.computed {
                content = content
                    .child(self.heading(bucket.clone()))
                    .child(div().px_3().py_1().child(self.selectable(lines.join("\n"))))
            }
        }
        content
    }
    fn box_tab(&self) -> Div {
        let t = self.theme;
        let Some(styles) = &self.styles else {
            return div();
        };
        let Some(b) = styles
            .bounds
            .as_ref()
            .or_else(|| find(self.root()?, self.style_node()?)?.bounds.as_ref())
        else {
            return div();
        };
        let edge = |part: &str, side: &str| -> String {
            let key = if part == "border" {
                format!("border-{side}-width")
            } else {
                format!("{part}-{side}")
            };
            styles
                .css
                .get(&key)
                .map(|v| v.trim_end_matches("px").to_owned())
                .filter(|v| v != "0")
                .unwrap_or_else(|| "–".into())
        };
        let mut inner = row()
            .justify_center()
            .min_w(px(96.))
            .h(px(28.))
            .px_2()
            .rounded(px(2.))
            .border_1()
            .border_color(t.series[0].opacity(0.6))
            .bg(t.series[0].opacity(0.22))
            .text_color(t.text)
            .child(format!("{:.0} × {:.0}", b.w, b.h));
        for (part, color) in [
            ("padding", t.series[1]),
            ("border", t.series[3]),
            ("margin", t.series[3].opacity(0.6)),
        ] {
            inner = column()
                .items_center()
                .relative()
                .px_2()
                .pb_1()
                .border_1()
                .border_color(color.opacity(0.7))
                .when(part == "border", |b| b.border_2())
                .bg(color.opacity(if part == "margin" { 0.1 } else { 0.16 }))
                .child(
                    row()
                        .w_full()
                        .h(px(18.))
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(t.muted)
                                .child(part.to_owned()),
                        )
                        .child(div().flex_1().text_center().child(edge(part, "top")))
                        .child(div().w(px(36.))),
                )
                .child(
                    row()
                        .gap_2()
                        .child(div().min_w(px(20.)).text_center().child(edge(part, "left")))
                        .child(inner)
                        .child(
                            div()
                                .min_w(px(20.))
                                .text_center()
                                .child(edge(part, "right")),
                        ),
                )
                .child(div().h(px(18.)).child(edge(part, "bottom")));
        }
        column()
            .p_4()
            .gap_4()
            .items_center()
            .text_size(px(11.))
            .font_family(t.mono)
            .child(inner)
            .child(
                row()
                    .gap_4()
                    .text_color(t.muted)
                    .child(self.selectable(format!("x {:.1}", b.x)))
                    .child(self.selectable(format!("y {:.1}", b.y)))
                    .child(self.selectable(format!("{:.1} × {:.1}", b.w, b.h))),
            )
    }
    /// The element's listeners and its ancestors', nearest first, as an event reaches them.
    fn listeners_tab(&self) -> Div {
        let t = self.theme;
        let mut content = column().py_1();
        let (Some(root), Some(id)) = (self.root(), self.style_node()) else {
            return content;
        };
        let mut any = false;
        for node in model::path(root, id)
            .into_iter()
            .rev()
            .filter_map(|id| find(root, id))
            .filter(|n| !n.listeners.is_empty())
        {
            any = true;
            content =
                content
                    .child(self.heading(model::label(node)))
                    .children(node.listeners.iter().map(|name| {
                        row()
                            .h(px(22.))
                            .px_3()
                            .gap_2()
                            .font_family(t.mono)
                            .text_size(px(12.))
                            .child(div().size(px(6.)).rounded(px(3.)).bg(t.accent.opacity(0.8)))
                            .child(
                                div()
                                    .text_color(t.text)
                                    .child(self.selectable(name.clone())),
                            )
                    }))
        }
        if !any {
            content = content
                .child(self.note("No event listeners on this element or the elements around it."))
        }
        content
    }
    /// A text or comment node has no style of its own; the pane shows its element's.
    fn borrowed_styles(&self) -> Option<String> {
        let node = self.selected_node().filter(|n| n.kind != "element")?;
        let what = if node.kind == "text" {
            "Text node"
        } else {
            "Comment node"
        };
        let owner = self
            .style_node()
            .filter(|id| *id != node.id)
            .and_then(|id| find(self.root()?, id))
            .map(model::label);
        Some(match owner {
            Some(owner) => format!("{what} · showing {owner}, its element"),
            None => format!("{what} · no styles of its own"),
        })
    }
    fn details_pane(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let content = match self.side {
            0 => self.styles_tab(cx),
            1 => self.computed_tab(),
            2 => self.box_tab(),
            _ => self.listeners_tab(),
        };
        let view = cx.weak_entity();
        column()
            .w(relative(self.split))
            .min_w(px(220.))
            .h_full()
            .flex_shrink_0()
            .bg(t.surface)
            .child(
                row().h(px(32.)).border_b_1().border_color(t.border).child(
                    div()
                        .id("side-tabs")
                        .h_full()
                        .flex_1()
                        .overflow_x_scroll()
                        .track_scroll(&self.scrolls.get("side-tabs"))
                        .child(self.tabs(true, cx)),
                ),
            )
            .when(self.side < 2, |c| {
                c.child(
                    row()
                        .h(px(32.))
                        .px_2()
                        .gap_1()
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            row()
                                .flex_1()
                                .min_w_0()
                                .h(px(24.))
                                .px_2()
                                .gap_1p5()
                                .rounded(px(4.))
                                .bg(t.sunken)
                                .border_1()
                                .border_color(t.border)
                                .child(icon(Icon::Filter).size(px(14.)).text_color(t.subtle))
                                .child(div().flex_1().min_w_0().child(sk_elements::text_input(
                                    &self.style_field,
                                    sk_elements::TextInputOptions {
                                        font_size: px(12.),
                                        tab_index: Some(0),
                                        placeholder: "Filter".into(),
                                        text_color: t.text,
                                        placeholder_color: t.subtle,
                                        caret_color: t.accent,
                                        selection_color: t.selected,
                                        ..Default::default()
                                    },
                                    sk_elements::TextInputHandlers::with_change(std::rc::Rc::new(
                                        move |text, _, _, cx| {
                                            let _ = view.update(cx, |v, cx| {
                                                v.style_needle = text.trim().to_lowercase();
                                                cx.notify()
                                            });
                                        },
                                    )),
                                    cx,
                                ))),
                        )
                        .when(self.side == 0, |r| {
                            r.child(self.tip(
                                self.bar_toggle(":hov", self.edit.hov, false, cx),
                                "Force element state",
                            ))
                            .child(self.tip(
                                self.bar_toggle(".cls", self.edit.cls, true, cx),
                                "Element classes",
                            ))
                        }),
                )
            })
            .when(self.side == 0, |c| {
                c.when_some(self.edit_bars(cx), |c, bars| c.child(bars))
            })
            .when_some(self.borrowed_styles(), |r, note| {
                r.child(
                    row()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .border_b_1()
                        .border_color(t.border)
                        .text_color(t.muted)
                        .child(icon(Icon::Info).size(px(14.)).text_color(t.subtle))
                        .child(div().flex_1().min_w_0().truncate().child(note)),
                )
            })
            .when_some(self.errors[0].clone(), |r, e| {
                r.child(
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
            .child(self.scroll_item(
                SIDE_AREAS[self.side],
                &format!("{:?}", self.style_node()),
                content,
            ))
    }
    pub fn window_title(&self) -> Option<String> {
        self.model
            .windows
            .iter()
            .flat_map(|ws| &ws.windows)
            .find(|win| Some(win.id) == self.window)
            .map(|win| {
                if win.title.is_empty() {
                    win.kind.clone()
                } else {
                    win.title.clone()
                }
            })
    }
    fn titlebar(&self, _w: &Window, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let window = self.window_title().unwrap_or_else(|| {
            if self.standalone {
                "No app"
            } else {
                "Connecting…"
            }
            .into()
        });
        let mut bar = row()
            .h(px(36.))
            .gap_2()
            .window_control_area(WindowControlArea::Drag)
            .pl(px(if cfg!(target_os = "macos") { 80. } else { 12. }))
            .child(icon(Icon::Logo).text_color(t.accent))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child(TITLE),
            )
            .child(div().text_color(t.subtle).child("/"))
            .child(
                self.tip(
                    self.clickable(
                        SharedString::from("window-switcher"),
                        Action::Menu(Menu::Windows),
                        cx,
                    )
                    .aria_label("Switch window")
                    .window_control_area(WindowControlArea::NoDrag)
                    .h(px(26.))
                    .max_w(px(280.))
                    .min_w_0()
                    .pl_2()
                    .pr_1()
                    .gap(px(6.))
                    .bg(t.hover)
                    .child(icon(Icon::Window).size(px(14.)).text_color(t.muted))
                    .child(div().truncate().child(window))
                    .child(icon(Icon::ChevronDown).size(px(14.)).text_color(t.muted)),
                    format!("Inspected window {}", self.window.unwrap_or_default()),
                ),
            )
            .when(self.mini_aot(), |bar| {
                bar.child(self.tip(
                    self.badge("Mini AOT", t.accent).id("mini-aot")
                        .window_control_area(WindowControlArea::NoDrag),
                    "Mini AOT runs without JavaScriptCore. The JavaScript debugger, console evaluation and heap snapshots are unavailable.",
                ))
            })
            .child(div().flex_1().h_full())
            .child(
                self.tip(
                    self.icon_toggle(
                        Icon::Settings,
                        "Settings",
                        self.settings_open,
                        Action::Settings(!self.settings_open),
                        cx,
                    )
                    .size(px(28.))
                    .window_control_area(WindowControlArea::NoDrag),
                    "Settings",
                ),
            )
            .child(
                self.tip_key(
                    self.icon_button(
                        Icon::Command,
                        "Command palette",
                        Action::Menu(Menu::Palette),
                        cx,
                    )
                    .size(px(28.))
                    .window_control_area(WindowControlArea::NoDrag),
                    "Command palette",
                    Some("Ctrl+Shift+P"),
                ),
            );
        #[cfg(not(windows))]
        let mut bar = bar.capture_any_mouse_down(|e, w, cx| {
            if e.button != MouseButton::Left
                || w.window_control_area_at(e.position) != Some(WindowControlArea::Drag)
            {
                return;
            }
            if e.click_count == 2 {
                #[cfg(target_os = "macos")]
                w.titlebar_double_click();
                #[cfg(not(target_os = "macos"))]
                w.zoom_window();
            } else {
                w.start_window_move();
            }
            cx.stop_propagation();
        });
        #[cfg(windows)]
        {
            let zoom = _w.is_maximized();
            let active = _w.is_window_active();
            let mut controls = row().h_full().ml_1();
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
                    self.clickable(SharedString::from(name), action, cx)
                        .aria_label(name)
                        .justify_center()
                        .child(glyph)
                        .w(px(46.))
                        .h_full()
                        .rounded(px(0.))
                        .border_0()
                        .font_family(t.icons)
                        .text_size(px(10.))
                        .line_height(px(10.))
                        .text_color(if active { t.text } else { t.text.opacity(0.45) })
                        .hover(move |s| {
                            if close {
                                s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                            } else {
                                s.bg(t.hover)
                            }
                        })
                        .active(move |s| {
                            if close {
                                s.bg(rgb(0xa52216)).text_color(rgb(0xffffff))
                            } else {
                                s.bg(t.pressed)
                            }
                        })
                        .window_control_area(area),
                );
            }
            bar = bar.child(controls);
        }
        #[cfg(not(windows))]
        if !cfg!(target_os = "macos") {
            for (name, glyph, area, action) in [
                (
                    "Minimize",
                    Icon::Minimize,
                    WindowControlArea::Min,
                    Action::Min,
                ),
                (
                    "Maximize",
                    Icon::Maximize,
                    WindowControlArea::Max,
                    Action::Max,
                ),
                (
                    "Close",
                    Icon::Close,
                    WindowControlArea::Close,
                    Action::Close,
                ),
            ] {
                bar = bar.child(
                    self.icon_button(glyph, name, action, cx)
                        .size(px(28.))
                        .mr_1()
                        .window_control_area(area),
                )
            }
        }
        bar
    }
    fn tabbar(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        row()
            .h(px(32.))
            .pl_2()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(t.border)
            .child(self.tip_key(
                self.icon_toggle(
                    Icon::Inspect,
                    "Pick an element",
                    self.picking,
                    Action::Pick,
                    cx,
                ),
                "Pick an element",
                Some("Ctrl+Shift+C"),
            ))
            .child(self.divider())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .id("panel-tabs")
                    .overflow_x_scroll()
                    .child(self.tabs(false, cx)),
            )
            .when(self.searchable(), |r| {
                r.child(self.tip_key(
                    self.icon_toggle(
                        Icon::Search,
                        "Find in panel",
                        self.search,
                        Action::Search,
                        cx,
                    ),
                    "Find in panel",
                    Some("Ctrl+F"),
                ))
            })
            .when(self.version == 1, |b| {
                b.child(self.tip(
                    self.icon_button(Icon::Refresh, "Refresh", Action::Refresh, cx),
                    "Refresh",
                ))
            })
            .child(self.tip_key(
                self.icon_toggle(
                    Icon::Terminal,
                    "Toggle console",
                    self.drawer || self.panel == 1,
                    Action::Drawer,
                    cx,
                ),
                "Console drawer",
                Some("Ctrl+`"),
            ))
    }
}
impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sk_elements::scrollbar::reset_frame();
        self.begin_texts(w);
        self.frames += 1;
        self.editor_focused = self.editor.focus_handle(cx).is_focused(w);
        self.sync_timeline();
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
            .text_size(px(12.))
            .font_family(t.ui)
            .font_weight(FontWeight::NORMAL)
            .line_height(px(18.))
            .text_color(t.text)
            .bg(t.surface)
            .on_mouse_move(cx.listener(|v, event: &MouseMoveEvent, w, cx| {
                v.mouse = (f32::from(event.position.x), f32::from(event.position.y));
                if let Some(slider) = &v.tools.slider {
                    v.send_tool(slider.update(f32::from(event.position.x)));
                }
                if let Some((i, start, width)) = v.tools.resize {
                    v.tools.widths[i] =
                        (width + f32::from(event.position.x) - start).clamp(48., 720.);
                    cx.notify();
                }
                if v.drag {
                    v.split = (1.
                        - f32::from(event.position.x) / f32::from(w.viewport_size().width))
                    .clamp(0.22, 0.68);
                    cx.notify()
                }
                if v.timeline.dragging(f32::from(event.position.x)) {
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &gpui::MouseUpEvent, _, cx| {
                    v.tools.resize = None;
                    v.tools.slider = None;
                    v.drag = false;
                    if v.timeline.release(f32::from(e.position.x)) {
                        cx.notify()
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|v, e: &MouseDownEvent, w, cx| v.text_menu(e, w, cx)),
            )
            .child(self.text_presses(cx))
            .child(
                column()
                    .bg(t.bar)
                    .child(self.titlebar(w, cx))
                    .child(self.tabbar(cx)),
            );
        if self.disabled {
            return shell.child(
                self.empty(
                    Icon::Ban,
                    "DevTools are turned off",
                    "The app disabled its devtools endpoint. Close this window and restart the app with devtools enabled.",
                )
                .child(self.primary("Close", Action::Close, cx).mt_2()),
            );
        }
        self.sources.narrow = f32::from(w.viewport_size().width) < 820.;
        let mut main = fill().bg(t.surface).children(self.paused_bar(cx));
        if let Some(reason) = &self.offline {
            main = main.child(
                row()
                    .h(px(32.))
                    .px_3()
                    .gap_2()
                    .bg(t.warn.opacity(0.1))
                    .border_b_1()
                    .border_color(t.border)
                    .text_color(t.warn)
                    .child(icon(Icon::Warning).size(px(14.)))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(self.selectable(format!("Lost connection · {reason}"))),
                    )
                    .child(
                        self.button("Reconnect", Action::Reconnect, cx)
                            .text_color(t.text),
                    ),
            )
        }
        if self.search
            && !matches!(
                self.menu,
                Some(Menu::Palette | Menu::Files | Menu::Declaration | Menu::Value)
            )
        {
            let count = if self.panel == 1 {
                self.lines().len()
            } else if self.panel == 2 {
                self.network_rows().len()
            } else if self.panel == 4 {
                self.heap_matches()
            } else {
                self.matches.len()
            };
            main = main.child(
                row()
                    .px_2()
                    .h(px(36.))
                    .gap_2()
                    .bg(t.bar)
                    .border_b_1()
                    .border_color(t.border)
                    .child(self.input(
                        if self.panel == 1 {
                            "Filter console"
                        } else if self.panel == 2 {
                            "Filter URLs"
                        } else if self.panel == 4 {
                            "Filter by name"
                        } else {
                            "Find by text, selector or node id"
                        },
                        cx,
                    ))
                    .child(div().text_color(t.muted).min_w(px(72.)).child(format!(
                        "{count} {}",
                        if count == 1 { "match" } else { "matches" }
                    )))
                    .child(self.icon_button(Icon::Close, "Close search", Action::Escape, cx)),
            )
        }
        if self.panel > 1
            && !self.settings_open
            && let Some(message) = &self.errors[self.panel]
        {
            main = main.child(
                row()
                    .px_3()
                    .h(px(32.))
                    .gap_2()
                    .text_color(t.error)
                    .bg(t.error.opacity(0.08))
                    .border_b_1()
                    .border_color(t.border)
                    .child(icon(Icon::Error).size(px(14.)))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(self.selectable(message.clone())),
                    )
                    .child(self.button("Retry", Action::Refresh, cx).text_color(t.text)),
            )
        }
        main = main.child(match self.panel {
            _ if self.settings_open => self.settings_view(cx),
            _ if self.standalone && self.panel != 3 => self.empty(
                Icon::Window,
                "No app is connected",
                "This inspector shows saved recordings. Press F12 in a running app to inspect it.",
            ),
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
            5 => self.application(cx),
            components::COMPONENTS => self.components_panel(cx),
            sources::SOURCES => self.sources_panel(cx),
            _ => self.issues_panel(cx),
        });
        if self.drawer && self.panel != 1 {
            main = main.child(
                column()
                    .h(relative(0.36))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(t.strong)
                    .child(self.console(cx)),
            )
        }
        shell = shell.child(main);
        if let Some(menu) = self.menu {
            shell = shell.child(self.popover(menu, w, cx))
        }
        if let Some(tip) = self.timeline_tip() {
            shell = shell.child(tip)
        }
        shell.child(self.text_releases(cx))
    }
}
