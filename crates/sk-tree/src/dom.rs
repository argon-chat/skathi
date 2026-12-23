//! The DOM surface the JS mirror nodes answer from.

use crate::live_state::{LiveRef, LiveStates};
use crate::tree::{self, Kind, Tree};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QueryMode {
    Descendants,
    Document,
    SelfOnly,
    Closest,
}

pub fn query(selector: &str, root: u32, mode: QueryMode) -> Result<Vec<u32>, String> {
    tree::read_tree(|t| {
        if t.node(root).is_none() {
            return Ok(Vec::new());
        }
        let ids: Vec<u32> = match mode {
            QueryMode::Descendants => descendants(t, root),
            QueryMode::Document => std::iter::once(root).chain(descendants(t, root)).collect(),
            QueryMode::SelfOnly => vec![root],
            QueryMode::Closest => ancestors_from(t, root),
        };
        // Live state answers `:hover` / `:active` / `:focus*` as a browser would; the cascade's matcher
        // says "would match" (`crate::live_state`).
        let live = LiveStates::take(t);
        let candidates: Vec<LiveRef<'_>> =
            ids.iter().map(|&id| LiveRef::new(t, id, &live)).collect();
        let result =
            sk_css::query_all_in(selector, &candidates, Some(LiveRef::new(t, root, &live)))?;
        for w in &result.warnings {
            crate::log::record("css", format!("[query] {w}"));
        }
        let mut matched: Vec<u32> = result.matched.iter().map(|&i| ids[i]).collect();
        if mode == QueryMode::Closest {
            matched.truncate(1);
        }
        Ok(matched)
    })
}

fn descendants(t: &Tree, id: u32) -> Vec<u32> {
    let mut out = Vec::new();
    fn walk(t: &Tree, id: u32, out: &mut Vec<u32>) {
        let Some(node) = t.node(id) else { return };
        for &c in &node.children {
            if t.node(c).is_some_and(|n| n.kind == Kind::Element) {
                out.push(c);
            }
            walk(t, c, out);
        }
    }
    walk(t, id, &mut out);
    out
}

fn ancestors_from(t: &Tree, id: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut cursor = id;
    // A corrupt parent chain must not hang the call.
    for _ in 0..4096 {
        match t.node(cursor) {
            Some(n) => {
                if n.kind == Kind::Element {
                    out.push(cursor);
                }
                if n.parent == 0 {
                    break;
                }
                cursor = n.parent;
            }
            None => break,
        }
    }
    out
}

/// A browser lays out on read; so does this: only for a node with no rectangle while the tree holds
/// changes no frame has taken (`onMounted` + `nextTick` measuring). Returns `true` when the answer
/// stays STALE (the host cannot draw inside a gpui input listener).
fn force_layout_if_unpainted(id: u32) -> bool {
    if id == 0 {
        return false;
    }
    if crate::render::bounds_of(id).is_some() {
        return false;
    }
    if !tree::read_tree(|t| t.node(id).is_some()) || !crate::layout_owed() {
        return false;
    }
    let before = crate::render::build_count();
    crate::sync_layout_by(crate::perf::SyncCaller::Bounds);
    crate::render::build_count() == before && crate::render::bounds_of(id).is_none()
}

/// The same forced layout for reads that depend on the node's content (`scrollWidth`/`scrollHeight`
/// and the writes clamped against them), also for a node that has a rectangle
/// (`list.append(row); list.scrollTop = list.scrollHeight`). Returns `true` when stale.
#[must_use]
pub(crate) fn layout_if_stale(id: u32) -> bool {
    if id == 0 || !tree::read_tree(|t| t.node(id).is_some()) || !crate::layout_owed() {
        return false;
    }
    let before = crate::render::build_count();
    crate::sync_layout_by(crate::perf::SyncCaller::Scroll);
    crate::render::build_count() == before
}

/// `getBoundingClientRect()` in CSS px relative to the APP ROOT (what `position: fixed` resolves
/// against); window-client coordinates would make floating-ui measure and clip in different spaces.
/// `None` = not painted; the `bool` says a missing answer is STALE.
pub fn bounds(id: u32) -> (Option<(f32, f32, f32, f32)>, bool) {
    let stale = force_layout_if_unpainted(id);
    (bounds_now(id), stale)
}

/// [`bounds`] for a script's geometry read: lays out first when changes are pending, as a
/// browser's forced reflow does.
pub(crate) fn current_bounds(id: u32) -> (Option<(f32, f32, f32, f32)>, bool) {
    if id == 0 || crate::render::bounds_of(id).is_none() {
        return bounds(id);
    }
    if crate::layout_owed() && tree::read_tree(|t| t.node(id).is_some()) {
        crate::sync_layout_by(crate::perf::SyncCaller::Bounds);
    }
    (bounds_now(id), false)
}

pub fn transformed(id: u32) -> Option<(f32, f32, f32, f32)> {
    let (x, y, w, h) = crate::render::transformed_of(id)?;
    let (ox, oy) = root_origin();
    let (sx, sy) = crate::scroll::unpainted_shift(id);
    Some((x - ox + sx, y - oy + sy, w, h))
}

fn root_origin() -> (f32, f32) {
    crate::render::bounds_of(tree::read_tree(|t| t.root))
        .map(|(rx, ry, _, _)| (rx, ry))
        .unwrap_or((0.0, 0.0))
}

/// How many element descendants `id` has and how many of them the last frame painted inside its
/// nearest scroll container (`id` itself counts). `None` outside a scroll container or before a paint.
/// Never lays out: a dev advisory must not change the frame it measures.
pub fn visible_share(id: u32) -> Option<(usize, usize)> {
    let (chain, ids) = tree::read_tree(|t| (ancestors_from(t, id), descendants(t, id)));
    let scroller = chain
        .into_iter()
        .find(|&a| crate::render::scroll_handle_of(a).is_some())?;
    let window = crate::windows::window_of_node(scroller);
    crate::windows::peek(window, |w| {
        let (vx, vy, vw, vh) = w.rect(scroller)?;
        let seen = ids
            .iter()
            .filter(|&id| {
                w.rect(*id).is_some_and(|(x, y, width, height)| {
                    x < vx + vw && x + width > vx && y < vy + vh && y + height > vy
                })
            })
            .count();
        Some((ids.len(), seen))
    })
    .flatten()
}

fn bounds_now(id: u32) -> Option<(f32, f32, f32, f32)> {
    let (x, y, w, h) = crate::render::bounds_of(id)?;
    let (ox, oy) = root_origin();
    let (sx, sy) = crate::scroll::unpainted_shift(id);
    Some((x - ox + sx, y - oy + sy, w, h))
}

/// The properties `getComputedStyle` answers, besides every custom property. Each ALWAYS has a value: a
/// browser's computed style has no "absent", and a component that reads `display` expects a keyword, not "".
pub const COMPUTED_PROPERTIES: &[&str] = &[
    "background-color",
    "line-height",
    "white-space",
    "font-family",
    "font",
    "padding",
    "margin",
    "border-radius",
    "border",
    "border-color",
    "border-width",
    "border-style",
    "top",
    "anchor-name",
    "anchor-scope",
    "position-anchor",
    "position-area",
    "position-try",
    "position-try-fallbacks",
    "position-try-order",
    "position-visibility",
    "right",
    "bottom",
    "left",
    "inset",
    "gap",
    "column-gap",
    "row-gap",
    "transition",
    "transition-timing-function",
    "content",
    "box-sizing",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "border-top",
    "border-top-color",
    "border-top-style",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-style",
    "border-left",
    "border-left-color",
    "border-left-style",
    "display",
    "grid-lanes-direction",
    "fit-tolerance",
    "grid-auto-flow",
    "grid-template-columns",
    "grid-template-rows",
    "position",
    "visibility",
    "content-visibility",
    "overflow-x",
    "overflow-y",
    "overflow",
    "box-decoration-break",
    "scrollbar-gutter",
    "haptic",
    "haptic-trigger",
    "haptic-effect",
    "haptic-intensity",
    "haptic-target",
    "haptic-min-interval",
    "haptic-sharpness",
    "haptic-texture",
    "haptic-texture-intensity",
    "opacity",
    "z-index",
    "pointer-events",
    "touch-action",
    "transform",
    "transform-origin",
    "transform-box",
    "zoom",
    "translate",
    "rotate",
    "scale",
    "perspective",
    "background-image",
    "mask-image",
    "filter",
    "will-change",
    "contain",
    "container-type",
    "container-name",
    "backdrop-filter",
    "animation-name",
    "animation-duration",
    "animation-delay",
    "animation-fill-mode",
    "animation-timeline",
    "animation-range",
    "animation-range-start",
    "animation-range-end",
    "scroll-timeline-name",
    "scroll-timeline-axis",
    "view-timeline-name",
    "view-timeline-axis",
    "view-timeline-inset",
    "timeline-scope",
    "transition-property",
    "transition-behavior",
    "transition-duration",
    "transition-delay",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "border-top-width",
    "border-right-width",
    "border-bottom-width",
    "border-left-width",
    "direction",
    "interpolate-size",
    "layout-transition",
    "dynamic-range-limit",
    "field-sizing",
    "text-box",
    "text-box-trim",
    "text-box-edge",
    "line-metrics",
    "line-leading",
    "font-size",
    "font-size-adjust",
    "font-weight",
    "font-style",
    "font-stretch",
    "font-width",
    "font-variation-settings",
    "color",
    "text-align",
    "text-shadow",
    "text-transition",
    "box-shadow",
    "outline-style",
    "outline-width",
    "outline-color",
    "outline-offset",
    "color-scheme",
    "image-rendering",
    "aspect-ratio",
    "corner-top-left-shape",
    "corner-top-right-shape",
    "corner-bottom-right-shape",
    "corner-bottom-left-shape",
    "flex-direction",
    "flex-wrap",
    "cursor",
];

/// One computed property of `id` (a [`COMPUTED_PROPERTIES`] name or a custom property); `None` for a node
/// not in the tree, or a name outside both.
pub fn computed_value(id: u32, name: &str) -> Option<String> {
    computed_for(id, name, "")
}

pub(crate) fn computed_for(id: u32, name: &str, pseudo: &str) -> Option<String> {
    tree::flush_pending_style();
    if matches!(
        name,
        "width" | "height" | "top" | "bottom" | "left" | "right" | "inset" | "transform-origin"
    ) || (["margin", "min-", "max-"]
        .iter()
        .any(|p| name.starts_with(p))
        && tree::read_tree(|t| {
            let computed = t.node(id).and_then(|n| n.computed.as_ref());
            computed.is_some_and(|cs| cs.extras.anchor.is_some())
        }))
    {
        current_bounds(id);
    }
    tree::read_tree(|t| {
        if pseudo.is_empty() {
            return computed_in(t, id, name);
        }
        let parent = t.node(id)?.computed.as_ref()?;
        let generated = match pseudo {
            "before" => parent.before.as_deref(),
            "after" => parent.after.as_deref(),
            _ => None,
        };
        if name == "content" && matches!(pseudo, "before" | "after") {
            return Some(
                generated.map_or_else(|| "none".into(), |p| sk_css::css_string(&p.content)),
            );
        }
        let mut cs = sk_css::ComputedStates {
            font_size: parent.font_size,
            computed_font: parent.computed_font.clone(),
            vars: parent.vars.clone(),
            ..Default::default()
        };
        if let Some(p) = generated {
            cs.base = p.style.clone();
            cs.extras = p.extras.clone();
        } else {
            cs.base = match pseudo {
                "placeholder" => parent.placeholder.clone(),
                "selection" => parent.selection.clone(),
                "marker" => parent.marker.clone(),
                "details-content" => parent.details_content.clone(),
                "file-selector-button" => parent.file_selector_button.clone(),
                "-webkit-inner-spin-button" => {
                    parent.inner_spin_button.as_ref().map(|p| p.base.clone())
                }
                "-webkit-slider-thumb" | "-moz-range-thumb" => {
                    parent.range_thumb.as_ref().map(|p| p.base.clone())
                }
                "-webkit-slider-runnable-track" | "-moz-range-track" => {
                    parent.range_track.as_ref().map(|p| p.base.clone())
                }
                "-webkit-color-swatch" | "-moz-color-swatch" => {
                    parent.color_swatch.as_ref().map(|p| p.base.clone())
                }
                "-webkit-color-swatch-wrapper" => {
                    parent.color_swatch_wrapper.as_ref().map(|p| p.base.clone())
                }
                _ => None,
            }?;
        }
        computed_with(t, id, name, &cs, true)
    })
}

/// `(name, value)` for every [`COMPUTED_PROPERTIES`] entry, then each custom property.
pub fn computed_entries(id: u32) -> Option<Vec<(String, String)>> {
    tree::flush_pending_style();
    tree::read_tree(|t| {
        let n = t.node(id)?;
        let mut out: Vec<(String, String)> = COMPUTED_PROPERTIES
            .iter()
            .filter_map(|&k| computed_in(t, id, k).map(|v| (k.to_string(), v)))
            .collect();
        if let Some(cs) = n.computed.as_ref() {
            out.extend(
                cs.vars
                    .iter()
                    .filter(|(k, _)| k.starts_with("--"))
                    .map(|(k, v)| (k.to_string(), v.to_string())),
            );
        }
        Some(out)
    })
}

#[cfg(test)]
/// [`computed_entries`] as `name=value` lines.
pub fn computed_style(id: u32) -> Option<String> {
    let mut out = String::new();
    for (k, v) in computed_entries(id)? {
        out.push_str(&k);
        out.push('=');
        out.push_str(&v);
        out.push('\n');
    }
    Some(out)
}

/// The font of `id`'s text: its own computed font, else its nearest styled ancestor's.
fn computed_font(t: &Tree, id: u32) -> Option<gpui::Font> {
    let mut at = id;
    while let Some(n) = t.node(at) {
        if let Some(c) = n.computed.as_ref() {
            return Some(c.computed_font.clone());
        }
        if n.parent == 0 || n.parent == at {
            return None;
        }
        at = n.parent;
    }
    None
}

pub(crate) fn current_color_in(
    t: &Tree,
    id: u32,
    overlay: Option<&gpui::StyleRefinement>,
    now: std::time::Instant,
) -> gpui::Hsla {
    std::iter::successors(Some(id), |&at| {
        Some(t.node(at)?.parent).filter(|&p| p != 0 && p != at)
    })
    .take(1024)
    .find_map(|at| {
        let base = &t.node(at)?.computed.as_ref()?.base;
        let animated = if at == id {
            overlay.and_then(|s| s.text.color)
        } else {
            tree::animation_overlay(at, base, now).and_then(|s| s.text.color)
        };
        animated.or(base.text.color)
    })
    .unwrap_or_else(gpui::black)
}

fn computed_length(value: gpui::DefiniteLength) -> String {
    match value {
        gpui::DefiniteLength::Absolute(v) => format!(
            "{}px",
            f32::from(v.to_pixels(gpui::px(sk_css::rem_basis())))
        ),
        gpui::DefiniteLength::Fraction(f) => format!("{}%", f * 100.),
        gpui::DefiniteLength::Calc { fraction, pixels } => {
            let px = f32::from(pixels);
            let op = if px < 0. { "-" } else { "+" };
            format!("calc({}% {op} {}px)", fraction * 100., px.abs())
        }
    }
}

fn computed_in(t: &Tree, id: u32, name: &str) -> Option<String> {
    let default = sk_css::ComputedStates::default();
    let cs = t.node(id)?.computed.as_ref().unwrap_or(&default);
    let forced = tree::with_forced_rungs(id, cs);
    let cs = forced.as_ref().unwrap_or(cs);
    computed_with(t, id, name, cs, false)
}

/// Used px of the lengths a box takes from its anchors, and its `anchor-center`.
fn anchored_value(
    id: u32,
    name: &str,
    cs: &sk_css::ComputedStates,
    pseudo: bool,
) -> Option<String> {
    use sk_css::anchor::{alignment_css, is_pending, Field};
    match name {
        "align-self" => return alignment_css(cs.extras.align_self).map(str::to_owned),
        "justify-self" => return alignment_css(cs.extras.justify_self).map(str::to_owned),
        _ => {}
    }
    if cs.extras.anchor.is_none() && !crate::anchor::was_placed(id) {
        return None;
    }
    let field = match name {
        "top" => Field::Top,
        "right" => Field::Right,
        "bottom" => Field::Bottom,
        "left" => Field::Left,
        "margin-top" => Field::MarginTop,
        "margin-right" => Field::MarginRight,
        "margin-bottom" => Field::MarginBottom,
        "margin-left" => Field::MarginLeft,
        "min-width" => Field::MinWidth,
        "min-height" => Field::MinHeight,
        "max-width" => Field::MaxWidth,
        "max-height" => Field::MaxHeight,
        _ => return None,
    };
    if field.is_size_bound() && !pseudo {
        let now = std::time::Instant::now();
        let running = tree::animation_overlay(id, &cs.base, now);
        if running.is_some_and(|style| field.of(&style).is_some()) {
            return None;
        }
    }
    let used = crate::anchor::used(id, field).filter(|_| !pseudo);
    if used.is_none() && is_pending(field.of(&cs.base)) {
        return Some(
            match field {
                Field::MaxWidth | Field::MaxHeight => "none",
                _ => "auto",
            }
            .into(),
        );
    }
    used.map(|px| format!("{px}px"))
}

fn computed_with(
    t: &Tree,
    id: u32,
    name: &str,
    cs: &sk_css::ComputedStates,
    pseudo: bool,
) -> Option<String> {
    if name.starts_with("--") {
        return tree::animated_variable(id, name).or_else(|| cs.vars.get(name).map(str::to_string));
    }
    if sk_css::haptics::property(name) {
        return cs
            .extras
            .haptics
            .as_deref()
            .unwrap_or(&Default::default())
            .css(name);
    }
    if let Some(name) = sk_css::anchor::property(name) {
        let turned = crate::anchor::turned(id).filter(|_| !pseudo);
        let anchor = match &turned {
            Some(look) => look.anchor.as_deref(),
            None => cs.extras.anchor.as_deref(),
        };
        if let Some(value) = sk_css::anchor::AnchorStyle::css(anchor, name) {
            return Some(value);
        }
    }
    if let Some(value) = anchored_value(id, name, cs, pseudo) {
        return Some(value);
    }
    let animations = |f: &dyn Fn(&sk_css::AnimationSpec) -> String| {
        cs.animations.iter().map(f).collect::<Vec<_>>().join(", ")
    };
    let transitions = |f: &dyn Fn(&sk_css::TransitionSpec) -> String| {
        cs.transitions.iter().map(f).collect::<Vec<_>>().join(", ")
    };
    let overlay = (!pseudo
        && matches!(
            name,
            "display"
                | "content-visibility"
                | "opacity"
                | "min-width"
                | "min-height"
                | "max-width"
                | "max-height"
                | "backdrop-filter"
                | "filter"
                | "color"
                | "background-color"
                | "background-image"
                | "mask-image"
                | "box-shadow"
                | "text-shadow"
                | "translate"
                | "rotate"
                | "scale"
                | "overflow"
                | "overflow-x"
                | "overflow-y"
        ))
    .then(|| tree::animation_overlay(id, &cs.base, std::time::Instant::now()))
    .flatten();
    let current_color = || {
        if pseudo {
            cs.base
                .text
                .color
                .unwrap_or_else(|| current_color_in(t, id, None, std::time::Instant::now()))
        } else {
            current_color_in(t, id, overlay.as_ref(), std::time::Instant::now())
        }
    };
    let read = |key: &str| computed_with(t, id, key, cs, pseudo);
    let inherited = || {
        std::iter::once(cs).chain(
            std::iter::successors(t.node(id), |n| t.node(n.parent))
                .take(1024)
                .filter_map(|n| n.computed.as_ref()),
        )
    };
    let rem = gpui::px(sk_css::rem_basis());
    let sides = ["top", "right", "bottom", "left"];
    let definite = |length: gpui::DefiniteLength, vertical: bool| {
        let (_, _, w, h) = t
            .node(id)
            .and_then(|n| crate::render::bounds_of(n.parent))
            .unwrap_or_default();
        format!(
            "{}px",
            f32::from(length.to_pixels(gpui::px(if vertical { h } else { w }).into(), rem))
        )
    };
    Some(match name {
        "content" => "normal".into(),
        "box-sizing" => if cs.base.vn_content_box == Some(true) {
            "content-box"
        } else {
            "border-box"
        }
        .into(),
        "background-color" => overlay
            .as_ref()
            .and_then(|s| s.background.as_ref())
            .or(cs.base.background.as_ref())
            .and_then(gpui::Fill::color)
            .and_then(|bg| bg.as_solid())
            .map_or_else(|| "rgba(0, 0, 0, 0)".into(), css_rgb),
        "background-image" => {
            let meshes = (overlay.as_ref())
                .and_then(|style| style.vn_background_meshes.as_ref())
                .or(cs.base.vn_background_meshes.as_ref());
            cs.extras
                .background_image_css(meshes.unwrap_or(&Default::default()))?
        }
        "mask-image" => {
            let meshes = (overlay.as_ref())
                .and_then(|style| style.vn_mask_meshes.as_ref())
                .or(cs.base.vn_mask_meshes.as_ref());
            cs.extras
                .mask_image_css(meshes.unwrap_or(&Default::default()))?
        }
        "line-height" => inherited()
            .find_map(|s| s.base.text.line_height)
            .filter(|h| *h != gpui::line_height_normal())
            .map_or_else(
                || "normal".into(),
                |h| {
                    format!(
                        "{}px",
                        f32::from(h.to_pixels(gpui::px(cs.font_size).into(), rem))
                    )
                },
            ),
        "white-space" => {
            use sk_css::WhiteSpaceMode::*;
            match cs
                .extras
                .white_space
                .unwrap_or_else(|| crate::render::white_space_at(t, id))
            {
                Normal => "normal",
                Nowrap => "nowrap",
                Pre => "pre",
                PreWrap => "pre-wrap",
                PreLine => "pre-line",
                BreakSpaces => "break-spaces",
            }
            .into()
        }
        "font-family" => inherited()
            .find_map(|s| s.extras.font_family_css.as_deref())
            .unwrap_or("system-ui")
            .to_owned(),
        "font" => {
            let mut fields = Vec::new();
            let style = read("font-style")?;
            if style != "normal" {
                fields.push(style);
            }
            let weight = read("font-weight")?;
            if weight != "400" {
                fields.push(weight);
            }
            fields.push(read("font-size")?);
            let line = read("line-height")?;
            if line != "normal" {
                fields.push(format!("/ {line}"));
            }
            fields.push(read("font-family")?);
            fields.join(" ")
        }
        "border-radius" => compact_sides(
            ["top-left", "top-right", "bottom-right", "bottom-left"]
                .map(|edge| read(&format!("border-{edge}-radius")).unwrap_or_default()),
        ),
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-left-radius"
        | "border-bottom-right-radius" => {
            let r = &cs.base.corner_radii;
            let v = match name {
                "border-top-left-radius" => r.top_left,
                "border-top-right-radius" => r.top_right,
                "border-bottom-left-radius" => r.bottom_left,
                _ => r.bottom_right,
            };
            format!("{}px", v.map_or(0., |v| f32::from(v.to_pixels(rem))))
        }
        "padding" | "margin" | "inset" | "border-color" | "border-width" | "border-style" => {
            compact_sides(sides.map(|side| {
                let key = if name == "inset" {
                    side.to_string()
                } else if let Some(kind) = name.strip_prefix("border-") {
                    format!("border-{side}-{kind}")
                } else {
                    format!("{name}-{side}")
                };
                read(&key).unwrap_or_default()
            }))
        }
        "border" => {
            let first = read("border-top")?;
            if sides[1..]
                .iter()
                .all(|side| read(&format!("border-{side}")).as_ref() == Some(&first))
            {
                first
            } else {
                String::new()
            }
        }
        "border-left" | "border-right" | "border-top" | "border-bottom" => format!(
            "{} {} {}",
            read(&format!("{name}-width"))?,
            read(&format!("{name}-style"))?,
            read(&format!("{name}-color"))?
        ),
        _ if name.starts_with("border-") && name.ends_with("-color") => {
            let side = name.strip_prefix("border-")?.strip_suffix("-color")?;
            if !sides.contains(&side) {
                return None;
            }
            css_rgb(
                side_of(&cs.base.vn_border_colors, side)
                    .flatten()
                    .or(cs.base.border_color)
                    .unwrap_or_else(current_color),
            )
        }
        _ if name.starts_with("border-") && name.ends_with("-style") => {
            let side = name.strip_prefix("border-")?.strip_suffix("-style")?;
            if !sides.contains(&side) {
                return None;
            }
            let style = side_of(&cs.base.vn_border_styles, side)
                .flatten()
                .map(gpui::BorderStyle::from)
                .or(cs.base.border_style);
            if edge_length(t, id, &cs.base, EdgeBox::Border, side) == 0. {
                "none".into()
            } else {
                border_style(style.unwrap_or_default()).into()
            }
        }
        "top" | "bottom" | "left" | "right" => match side_of(&cs.base.inset, name) {
            Some(gpui::Length::Definite(v)) => definite(v, matches!(name, "top" | "bottom")),
            _ => "auto".into(),
        },
        "row-gap" | "column-gap" => (if name == "row-gap" {
            cs.base.gap.height
        } else {
            cs.base.gap.width
        })
        .map_or_else(|| "normal".into(), |v| definite(v, name == "row-gap")),
        "gap" => {
            let row = read("row-gap")?;
            let col = read("column-gap")?;
            if row == col {
                row
            } else {
                format!("{row} {col}")
            }
        }
        "transition-timing-function" if cs.transitions.is_empty() => "ease".into(),
        "transition-timing-function" => transitions(&|s| easing(s.easing)),
        "transition" if cs.transitions.is_empty() => "all".into(),
        "transition" => transitions(&|s| {
            let mut result = vec![s.property.name().to_owned()];
            if !s.duration.is_zero() || s.delay.as_secs_f64() != 0. {
                result.push(secs(s.duration));
            }
            if s.easing != sk_css::Easing::Ease {
                result.push(easing(s.easing));
            }
            if s.delay.as_secs_f64() != 0. {
                result.push(signed_secs(s.delay));
            }
            if s.allow_discrete {
                result.push("allow-discrete".into());
            }
            result.join(" ")
        }),
        "min-inline-size" => read("min-width")?,
        "min-block-size" => read("min-height")?,
        "max-inline-size" => read("max-width")?,
        "max-block-size" => read("max-height")?,
        "min-width" | "min-height" | "max-width" | "max-height" => {
            let minimum = name.starts_with("min-");
            let bound = |style: &gpui::StyleRefinement| {
                let size = if minimum {
                    &style.min_size
                } else {
                    &style.max_size
                };
                if name.ends_with("width") {
                    size.width
                } else {
                    size.height
                }
            };
            match overlay.as_ref().and_then(bound).or_else(|| bound(&cs.base)) {
                Some(gpui::Length::Definite(v)) => computed_length(v),
                Some(gpui::Length::VnCalcSize(v)) if v.is_basis() => v.basis.as_str().into(),
                _ => if minimum { "auto" } else { "none" }.into(),
            }
        }
        "width" | "height" if pseudo => match if name == "width" {
            cs.base.size.width
        } else {
            cs.base.size.height
        } {
            Some(gpui::Length::Definite(v)) => definite(v, name == "height"),
            _ => "auto".into(),
        },
        "grid-lanes-direction" => match cs.base.vn_grid_lanes_direction.unwrap_or_default() {
            gpui::GridLanesDirection::Normal => "normal",
            gpui::GridLanesDirection::Row => "row",
            gpui::GridLanesDirection::Column => "column",
        }
        .into(),
        "fit-tolerance" => match cs.base.vn_fit_tolerance.unwrap_or_default() {
            gpui::FitTolerance::Normal => "normal".into(),
            gpui::FitTolerance::Infinite => "infinite".into(),
            gpui::FitTolerance::Length(value) => computed_length(value),
        },
        "grid-auto-flow" => match cs.base.vn_grid_auto_flow.unwrap_or_default() {
            gpui::GridAutoFlow::Row => "row",
            gpui::GridAutoFlow::Column => "column",
            gpui::GridAutoFlow::RowDense => "dense",
            gpui::GridAutoFlow::ColumnDense => "column dense",
        }
        .into(),
        "grid-template-columns" | "grid-template-rows"
            if cs.base.display == Some(gpui::Display::GridLanes) =>
        {
            let win = crate::windows::window_of_node_in(t, id);
            crate::windows::peek(win, |w| {
                let lanes = w.lanes.get(&id)?;
                if lanes.columns != (name == "grid-template-columns") || lanes.positions.is_empty()
                {
                    return None;
                }
                Some(
                    lanes
                        .positions
                        .iter()
                        .map(|p| format!("{}px", p.end - p.start))
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
            .flatten()
            .unwrap_or_else(|| "none".into())
        }
        "display" => match overlay
            .as_ref()
            .and_then(|style| style.display)
            .or(cs.base.display)
            .unwrap_or(gpui::Display::Block)
        {
            gpui::Display::Block => "block",
            gpui::Display::Flex => "flex",
            gpui::Display::Grid => "grid",
            gpui::Display::GridLanes if cs.extras.inline_level == Some(true) => "inline-grid-lanes",
            gpui::Display::GridLanes => "grid-lanes",
            gpui::Display::None => "none",
        }
        .into(),
        // `fixed` is laid out as absolute (see the mapper) but the AUTHORED value is what a
        // component reads back, and @floating-ui branches on exactly this string.
        "position" => match (cs.extras.fixed, cs.base.position) {
            (Some(true), _) => "fixed",
            _ if cs.extras.sticky == Some(true) => "sticky",
            (_, Some(gpui::Position::Absolute)) => "absolute",
            (_, Some(gpui::Position::Relative)) if cs.extras.positioned == Some(true) => "relative",
            _ => "static",
        }
        .into(),
        // The CSS value, inherited, not gpui's paint switch: a screen-reader-only box paints nothing
        // but is `visible` (render::css_visible).
        "visibility" => if crate::render::css_visible(t, id) {
            "visible"
        } else {
            "hidden"
        }
        .into(),
        // `auto` and `clip` as computed (sk_css::Extras::overflow_names), not the `scroll` and
        // `hidden` gpui folds them into.
        "overflow-x" | "overflow-y" | "overflow" => {
            use gpui::Refineable as _;
            let mut style = (*cs.base).clone();
            if let Some(overlay) = &overlay {
                style.refine(overlay);
            }
            let [x, y] = cs.extras.overflow_names(&style);
            match name {
                "overflow-x" => x.to_string(),
                "overflow-y" => y.to_string(),
                _ if x == y => x.to_string(),
                _ => format!("{x} {y}"),
            }
        }
        "box-decoration-break" => if cs.extras.clone_decoration == Some(true) {
            "clone"
        } else {
            "slice"
        }
        .into(),
        "scrollbar-gutter" => match cs.extras.scrollbar_gutter {
            Some(sk_css::ScrollbarGutter::Stable) => "stable",
            Some(sk_css::ScrollbarGutter::Both) => "stable both-edges",
            _ => "auto",
        }
        .into(),
        "content-visibility" => if overlay
            .as_ref()
            .and_then(|style| style.vn_content_hidden)
            .or(cs.base.vn_content_hidden)
            == Some(true)
        {
            "hidden"
        } else {
            "visible"
        }
        .into(),
        "opacity" => format!(
            "{}",
            overlay
                .as_ref()
                .and_then(|style| style.opacity)
                .or(cs.base.opacity)
                .unwrap_or(1.0)
        ),
        "z-index" => cs
            .extras
            .z()
            .map(|z| z.to_string())
            .unwrap_or_else(|| "auto".into()),
        "pointer-events" => if cs.extras.pointer_events_none == Some(true) {
            "none"
        } else {
            "auto"
        }
        .into(),
        // The function list, not the `matrix()` a browser resolves to: it is what the cascade holds,
        // and floating-ui only tests it against `"none"`.
        "transform" => transform_text(cs.base.vn_transform),
        "transform-box" => {
            use gpui::VnTransformBox as T;
            match cs.base.vn_transform_box.unwrap_or_default() {
                T::Content => "content-box",
                T::Border => "border-box",
                T::Fill => "fill-box",
                T::Stroke => "stroke-box",
                T::View => "view-box",
            }
            .into()
        }
        "transform-origin" => {
            let (mut w, mut h) =
                crate::render::bounds_of(id).map_or((0.0, 0.0), |(_, _, w, h)| (w, h));
            if let Some(zoom) = cs.effective_zoom {
                w /= zoom;
                h /= zoom;
            }
            if matches!(
                cs.base.vn_transform_box,
                Some(gpui::VnTransformBox::Content | gpui::VnTransformBox::Fill)
            ) {
                use gpui::{px, Refineable as _};
                let mut style = gpui::Style::default();
                style.refine(&cs.base);
                let reference = style.transform_reference_box(
                    gpui::Bounds::new(gpui::Point::default(), gpui::size(px(w), px(h))),
                    px(sk_css::rem_basis()),
                );
                w = reference.size.width.into();
                h = reference.size.height.into();
            }
            let (ox, oy) = cs
                .base
                .vn_transform_origin
                .or(cs.base.vn_transform.map(|t| t.origin))
                .unwrap_or(gpui::TransformSpec::CENTRE_ORIGIN);
            format!("{}px {}px", ox.resolve(w), oy.resolve(h))
        }
        "zoom" => cs.extras.zoom.unwrap_or(1.).to_string(),
        "translate" => overlay
            .as_ref()
            .and_then(|style| style.vn_translate)
            .or(cs.base.vn_translate)
            .map_or_else(|| "none".into(), sk_css::translate_css),
        "scale" => overlay
            .as_ref()
            .and_then(|style| style.vn_scale)
            .or(cs.base.vn_scale)
            .flatten()
            .map_or_else(|| "none".into(), sk_css::scale_css),
        "rotate" => overlay
            .as_ref()
            .and_then(|style| style.vn_rotate)
            .or(cs.base.vn_rotate)
            .map_or_else(|| "none".into(), sk_css::rotate_css),
        "box-shadow" => sk_css::box_shadow_css(
            overlay
                .as_ref()
                .and_then(|style| style.box_shadow.as_deref())
                .or(cs.base.box_shadow.as_deref())
                .unwrap_or_default(),
            current_color(),
        ),
        "text-align" => {
            let declared = std::iter::successors(t.node(id), |n| t.node(n.parent))
                .take(1024)
                .find_map(|n| n.computed.as_ref().and_then(|cs| cs.base.text.text_align));
            match declared {
                None => "start",
                Some(gpui::TextAlign::Justify) => "justify",
                Some(gpui::TextAlign::Center) => "center",
                Some(gpui::TextAlign::Right) => "right",
                Some(_) => "left",
            }
            .into()
        }
        "outline-style" | "outline-width" | "outline-color" | "outline-offset" => {
            let ring = if pseudo {
                cs.base.vn_outline
            } else {
                tree::animated_outline(id, cs, live_outline(t, id, cs))
            };
            let drawn = ring.filter(|r| r.width > gpui::px(0.0));
            match name {
                "outline-style" => match drawn.map(|r| r.style) {
                    None => "none",
                    Some(style) => border_style(style),
                }
                .into(),
                "outline-width" => format!("{}px", drawn.map_or(0.0, |r| f32::from(r.width))),
                "outline-offset" => format!("{}px", ring.map_or(0.0, |r| f32::from(r.offset))),
                _ => match ring {
                    Some(r) => css_rgb(r.color),
                    None => computed_in(t, id, "color")?,
                },
            }
        }
        "perspective" => "none".into(),
        "will-change" => "auto".into(),
        "contain" => "none".into(),
        "container-type" => match cs.extras.container_type.unwrap_or(0) {
            0 => "normal",
            sk_css::container::INLINE => "inline-size",
            _ => "size",
        }
        .into(),
        "container-name" => match cs.extras.container_name.clone().flatten() {
            Some(names) => names.join(" "),
            None => "none".into(),
        },
        "filter" => {
            let animated = overlay.as_ref().and_then(|style| style.vn_filter.as_ref());
            // As it is painted: a list that runs over a `url()` replaces it.
            let runs = animated.is_some_and(|list| !list.is_empty());
            match cs.extras.filter_url().filter(|_| !runs) {
                Some(url) => format!("url(\"{url}\")"),
                None => (animated.or(cs.base.vn_filter.as_ref())).map_or("none".into(), |list| {
                    sk_css::filter_css(list, current_color())
                }),
            }
        }
        "backdrop-filter" => {
            let list = (overlay.as_ref())
                .and_then(|style| style.vn_backdrop_filter.as_ref())
                .or(cs.base.vn_backdrop_filter.as_ref());
            list.map_or("none".into(), |list| {
                sk_css::filter_css(list, gpui::black())
            })
        }
        // reka-ui's `Presence` reads `animationName` to decide whether to wait for `animationend`, so
        // this must be the truth or an exit animation never plays or never finishes.
        "animation-name" if cs.animations.is_empty() => "none".into(),
        "animation-duration" | "animation-delay" if cs.animations.is_empty() => "0s".into(),
        "animation-fill-mode" if cs.animations.is_empty() => "none".into(),
        "animation-timeline" if cs.animations.is_empty() => "auto".into(),
        "animation-range" | "animation-range-start" | "animation-range-end"
            if cs.animations.is_empty() =>
        {
            "normal".into()
        }
        "animation-timeline" => animations(&|s| s.timeline.to_css()),
        "animation-range" => animations(&|s| sk_css::timeline::range_css(&s.range)),
        "animation-range-start" => {
            animations(&|s| sk_css::timeline::range_edge_css(&s.range[0], 0.0))
        }
        "animation-range-end" => {
            animations(&|s| sk_css::timeline::range_edge_css(&s.range[1], 1.0))
        }
        "scroll-timeline-name"
        | "scroll-timeline-axis"
        | "view-timeline-name"
        | "view-timeline-axis"
        | "view-timeline-inset"
        | "timeline-scope" => {
            let none = Default::default();
            return cs
                .extras
                .timelines
                .as_deref()
                .unwrap_or(&none)
                .computed(name);
        }
        "animation-name" => animations(&|s| {
            if s.name.is_empty() {
                "none".into()
            } else {
                s.name.to_string()
            }
        }),
        "animation-duration" => animations(&|s| {
            if s.scroll_driven() && s.duration.is_zero() {
                "auto".into()
            } else {
                secs(s.duration)
            }
        }),
        "animation-delay" => animations(&|s| signed_secs(s.delay)),
        "animation-fill-mode" => animations(&|s| {
            match s.fill {
                sk_css::FillMode::None => "none",
                sk_css::FillMode::Forwards => "forwards",
                sk_css::FillMode::Backwards => "backwards",
                sk_css::FillMode::Both => "both",
            }
            .to_string()
        }),
        "transition-behavior" if cs.transitions.is_empty() => "normal".into(),
        "transition-behavior" => transitions(&|s| {
            if s.allow_discrete {
                "allow-discrete"
            } else {
                "normal"
            }
            .into()
        }),
        "transition-property" if cs.transitions.is_empty() => "all".into(),
        "transition-duration" | "transition-delay" if cs.transitions.is_empty() => "0s".into(),
        "transition-property" => transitions(&|s| s.property.name().to_string()),
        "transition-duration" => transitions(&|s| secs(s.duration)),
        "transition-delay" => transitions(&|s| signed_secs(s.delay)),
        "width" | "height" => {
            let size = crate::svg::rect_dimension(t, id, name).unwrap_or_else(|| {
                crate::render::bounds_of(id)
                    .map(|(_, _, w, h)| {
                        (if name == "width" { w } else { h }) / cs.effective_zoom.unwrap_or(1.)
                    })
                    .unwrap_or_default()
            });
            format!("{size}px")
        }
        _ if edge_of(name).is_some() => edge_px(t, id, cs, name)?,
        "direction" => "ltr".into(),
        "interpolate-size" => {
            if crate::inherit::interpolate_keywords(t, id, cs.extras.interpolate_size) {
                "allow-keywords"
            } else {
                "numeric-only"
            }
        }
        .into(),
        "layout-transition" => match cs.extras.layout_transition.flatten() {
            None => "none".into(),
            Some(s) => {
                let mut out = format!("{} {}", secs(s.duration), easing(s.easing));
                if !s.delay.is_zero() {
                    out.push(' ');
                    out.push_str(&signed_secs(s.delay));
                }
                out
            }
        },
        "text-transition" => match cs.extras.text_transition.flatten() {
            None => "none".into(),
            Some(s) => format!("numeric {} {}", secs(s.duration), easing(s.easing)),
        },
        "dynamic-range-limit" => crate::inherit::dynamic_range_limit_in(t, id).to_css(),
        "touch-action" => crate::inherit::layout_value(t, id, false, |x| x.touch_action).to_css(),
        "field-sizing" => crate::inherit::layout_value(t, id, false, |x| x.field_sizing)
            .as_str()
            .into(),
        "text-box-trim" => crate::inherit::layout_value(t, id, false, |x| x.text_box_trim)
            .as_str()
            .into(),
        "text-box-edge" => crate::inherit::layout_value(t, id, true, |x| x.text_box_edge)
            .as_str()
            .into(),
        "text-box" => crate::inherit::layout_value(t, id, true, |x| x.text_box_edge).shorthand(
            crate::inherit::layout_value(t, id, false, |x| x.text_box_trim),
        ),
        "line-metrics" => match crate::inherit::line_box(t, id).metrics {
            gpui::LineMetrics::Auto => "auto",
            gpui::LineMetrics::Snapped => "snapped",
        }
        .into(),
        "line-leading" => match crate::inherit::line_box(t, id).leading {
            gpui::LineLeading::Split => "split",
            gpui::LineLeading::Above => "above",
        }
        .into(),
        "font-size-adjust" => {
            use gpui::{FontAspect, FontSizeAdjust};
            let number = |value: f32| ((value * 10000.).round() / 10000.).to_string();
            let (aspect, value) = match crate::inherit::font_size_adjust(t, id) {
                FontSizeAdjust::None => return Some("none".into()),
                FontSizeAdjust::FromFont(aspect) => {
                    let font = computed_font(t, id);
                    let value = font.and_then(|font| sk_css::font_aspect(&font, aspect));
                    (aspect, value.map_or_else(|| "from-font".into(), number))
                }
                FontSizeAdjust::Ratio(aspect, ratio) => (aspect, number(ratio)),
            };
            match aspect {
                FontAspect::ExHeight => value,
                FontAspect::CapHeight => format!("cap-height {value}"),
                FontAspect::ChWidth => format!("ch-width {value}"),
                FontAspect::IcWidth => format!("ic-width {value}"),
            }
        }
        "font-weight"
        | "font-style"
        | "font-stretch"
        | "font-width"
        | "font-variation-settings" => {
            let font = computed_font(t, id).unwrap_or_default();
            match name {
                "font-weight" => font.weight.0.to_string(),
                "font-style" => sk_css::font_style_css(font.style, font.oblique_angle),
                "font-variation-settings" => sk_css::font_variations_css(&font.variations),
                _ => sk_css::font_width_css(font.width),
            }
        }
        "font-size" => {
            let mut px = None;
            let mut at = id;
            while let Some(n) = t.node(at) {
                if let Some(c) = n.computed.as_ref() {
                    px = Some(c.font_size);
                    break;
                }
                if n.parent == 0 || n.parent == at {
                    break;
                }
                at = n.parent;
            }
            format!("{}px", px.unwrap_or_else(sk_css::rem_basis))
        }
        "color" => css_rgb(current_color()),
        "image-rendering" => sk_css::image_rendering(&cs.vars).into(),
        "color-scheme" => cs
            .vars
            .get(sk_css::COLOR_SCHEME)
            .unwrap_or("normal")
            .to_string(),
        "aspect-ratio" => match cs.base.aspect_ratio {
            Some(r) if r > 0.0 => format!("{r} / 1"),
            Some(r) if r < 0.0 => format!("auto {} / 1", -r),
            _ => "auto".into(),
        },
        "corner-top-left-shape"
        | "corner-top-right-shape"
        | "corner-bottom-right-shape"
        | "corner-bottom-left-shape" => {
            let s = &cs.base.vn_corner_shapes;
            let shape = match name {
                "corner-top-left-shape" => s.top_left,
                "corner-top-right-shape" => s.top_right,
                "corner-bottom-right-shape" => s.bottom_right,
                _ => s.bottom_left,
            };
            sk_css::corner_shape_css(shape.unwrap_or_default())
        }
        "flex-direction" => match cs.base.flex_direction.unwrap_or_default() {
            gpui::FlexDirection::Row => "row",
            gpui::FlexDirection::RowReverse => "row-reverse",
            gpui::FlexDirection::Column => "column",
            gpui::FlexDirection::ColumnReverse => "column-reverse",
        }
        .into(),
        "flex-wrap" => match cs.base.flex_wrap.unwrap_or_default() {
            gpui::FlexWrap::NoWrap => "nowrap",
            gpui::FlexWrap::Wrap => "wrap",
            gpui::FlexWrap::WrapReverse => "wrap-reverse",
        }
        .into(),
        "cursor" => cursor_keyword(t, id).into(),
        "text-shadow" => {
            let shadows = overlay
                .as_ref()
                .and_then(|s| s.text.text_shadow.as_deref())
                .or_else(|| {
                    std::iter::successors(t.node(id), |n| t.node(n.parent))
                        .take(1024)
                        .find_map(|n| n.computed.as_ref()?.base.text.text_shadow.as_deref())
                });
            sk_css::text_shadow_css(shadows.unwrap_or_default(), current_color())
        }
        _ => return None,
    })
}

/// `cursor` inherits; the keyword the nearest declaration mapped to.
fn cursor_keyword(t: &Tree, id: u32) -> &'static str {
    use gpui::CursorStyle as C;
    let mut at = id;
    let mut found = None;
    while let Some(n) = t.node(at) {
        found = n.computed.as_ref().and_then(|c| c.base.mouse_cursor);
        if found.is_some() || n.parent == 0 || n.parent == at {
            break;
        }
        at = n.parent;
    }
    match found {
        None => "auto",
        Some(C::Arrow) => "default",
        Some(C::IBeam) => "text",
        Some(C::Crosshair) => "crosshair",
        Some(C::ClosedHand) => "grabbing",
        Some(C::OpenHand) => "grab",
        Some(C::PointingHand) => "pointer",
        Some(C::ResizeLeft) => "w-resize",
        Some(C::ResizeRight) => "e-resize",
        Some(C::ResizeLeftRight) => "ew-resize",
        Some(C::ResizeUp) => "n-resize",
        Some(C::ResizeDown) => "s-resize",
        Some(C::ResizeUpDown) => "ns-resize",
        Some(C::ResizeUpLeftDownRight) => "nwse-resize",
        Some(C::ResizeUpRightDownLeft) => "nesw-resize",
        Some(C::ResizeColumn) => "col-resize",
        Some(C::ResizeRow) => "row-resize",
        Some(C::IBeamCursorForVerticalLayout) => "vertical-text",
        Some(C::OperationNotAllowed) => "not-allowed",
        Some(C::DragLink) => "alias",
        Some(C::DragCopy) => "copy",
        Some(C::ContextualMenu) => "context-menu",
        Some(C::Help) => "help",
        Some(C::Progress) => "progress",
        Some(C::Wait) => "wait",
        Some(C::Move) => "move",
        Some(C::AllScroll) => "all-scroll",
        Some(C::Cell) => "cell",
        Some(C::ZoomIn) => "zoom-in",
        Some(C::ZoomOut) => "zoom-out",
        Some(C::NoDrop) => "no-drop",
        Some(C::Hidden) => "none",
    }
}

#[derive(Clone, Copy)]
enum EdgeBox {
    Padding,
    Margin,
    Border,
}

fn edge_of(name: &str) -> Option<(EdgeBox, &str)> {
    if let Some(side) = name.strip_prefix("padding-") {
        return Some((EdgeBox::Padding, side));
    }
    if let Some(side) = name.strip_prefix("margin-") {
        return Some((EdgeBox::Margin, side));
    }
    let side = name.strip_prefix("border-")?.strip_suffix("-width")?;
    Some((EdgeBox::Border, side))
}

fn side_of<T: Clone + std::fmt::Debug + Default + PartialEq>(
    edges: &gpui::EdgesRefinement<T>,
    side: &str,
) -> Option<T> {
    match side {
        "top" => edges.top.clone(),
        "right" => edges.right.clone(),
        "bottom" => edges.bottom.clone(),
        "left" => edges.left.clone(),
        _ => None,
    }
}

/// A padding, margin or border-width longhand as a browser resolves it: px, a percentage of the parent's width
/// (every side, as CSS has it), `auto` margins as 0.
fn edge_px(t: &Tree, id: u32, cs: &sk_css::ComputedStates, name: &str) -> Option<String> {
    let (which, side) = edge_of(name)?;
    Some(format!("{}px", edge_length(t, id, &cs.base, which, side)))
}

fn edge_length(
    t: &Tree,
    id: u32,
    style: &gpui::StyleRefinement,
    which: EdgeBox,
    side: &str,
) -> f32 {
    let rem = gpui::px(sk_css::rem_basis());
    let parent_width = || {
        let parent = t.node(id).map(|n| n.parent).unwrap_or(0);
        let w = crate::render::bounds_of(parent).map_or(0.0, |(_, _, w, _)| w);
        gpui::AbsoluteLength::Pixels(gpui::px(w))
    };
    let px = match which {
        EdgeBox::Padding => side_of(&style.padding, side)
            .map_or(gpui::px(0.0), |l| l.to_pixels(parent_width(), rem)),
        EdgeBox::Margin => match side_of(&style.margin, side) {
            Some(gpui::Length::Definite(l)) => l.to_pixels(parent_width(), rem),
            Some(gpui::Length::Auto | gpui::Length::VnCalcSize(_)) | None => gpui::px(0.0),
        },
        EdgeBox::Border => {
            side_of(&style.border_widths, side).map_or(gpui::px(0.0), |l| l.to_pixels(rem))
        }
    };
    f32::from(px)
}

pub(crate) fn resize_box(id: u32, scale: f32) -> [f32; 8] {
    tree::read_tree(|t| {
        let bounds = crate::render::bounds_of(id).map(|(_, _, w, h)| (w, h));
        let (bw, bh) = bounds
            .or_else(|| crate::svg::observed_size(t, id))
            .unwrap_or_default();
        let mut x = 0.;
        let mut y = 0.;
        let (mut w, mut h) = (bw, bh);
        if bounds.is_some()
            && let Some(cs) = t.node(id).and_then(|n| n.computed.as_ref())
        {
            let style = tree::layout_style(id, cs);
            let rem = gpui::px(sk_css::rem_basis());
            let mut basis = None;
            let mut padding = |side| {
                side_of(&style.padding, side).map_or(0., |l| {
                    let px = match l {
                        gpui::DefiniteLength::Absolute(a) => a.to_pixels(rem),
                        _ => {
                            let width = basis.get_or_insert_with(|| {
                                let parent = t.node(id).map_or(0, |n| n.parent);
                                gpui::px(
                                    crate::render::bounds_of(parent).map_or(0., |(_, _, w, _)| w),
                                )
                            });
                            l.to_pixels((*width).into(), rem)
                        }
                    };
                    f32::from(px)
                })
            };
            let border = |side| edge_length(t, id, &style, EdgeBox::Border, side);
            x = padding("left");
            y = padding("top");
            w = (bw - x - padding("right") - border("left") - border("right")).max(0.);
            h = (bh - y - padding("bottom") - border("top") - border("bottom")).max(0.);
        }
        let (dw, dh) = ((w * scale).round(), (h * scale).round());
        [x, y, w, h, bw, bh, dw, dh]
    })
}

fn compact_sides(values: [String; 4]) -> String {
    let [a, b, c, d] = &values;
    let n = if b != d {
        4
    } else if a != c {
        3
    } else if a != b {
        2
    } else {
        1
    };
    values[..n].join(" ")
}

fn border_style(style: gpui::BorderStyle) -> &'static str {
    match style {
        gpui::BorderStyle::Dashed => "dashed",
        gpui::BorderStyle::Dotted => "dotted",
        gpui::BorderStyle::Double => "double",
        _ => "solid",
    }
}

fn easing(value: sk_css::Easing) -> String {
    use sk_css::{Easing::*, StepPosition::*};
    match value {
        Linear => "linear".into(),
        Ease => "ease".into(),
        EaseIn => "ease-in".into(),
        EaseOut => "ease-out".into(),
        EaseInOut => "ease-in-out".into(),
        CubicBezier(x, y, u, v) => format!("cubic-bezier({x}, {y}, {u}, {v})"),
        Steps(n, pos) => match pos {
            JumpEnd => format!("steps({n})"),
            JumpStart => format!("steps({n}, start)"),
            JumpNone => format!("steps({n}, jump-none)"),
            JumpBoth => format!("steps({n}, jump-both)"),
        },
        Spring(spring) => match spring.shape() {
            sk_css::SpringShape::Bounce(0.) => "spring()".into(),
            sk_css::SpringShape::Bounce(bounce) => format!("spring({bounce})"),
            sk_css::SpringShape::Physical {
                mass,
                stiffness,
                damping,
            } => format!("spring({mass} {stiffness} {damping})"),
        },
    }
}

fn secs(d: std::time::Duration) -> String {
    format!("{}s", d.as_secs_f32())
}

fn signed_secs(d: sk_css::Delay) -> String {
    format!("{}s", d.as_secs_f64() as f32)
}

/// The outline drawn now: the base ring under each state rung that holds, in the renderer's order.
fn live_outline(t: &Tree, id: u32, cs: &sk_css::ComputedStates) -> Option<gpui::Outline> {
    use crate::live_state::{active_holds, focus_holds};
    use sk_css::Interaction as I;
    let mut ring = cs.base.vn_outline;
    let mut over = |rung: Option<&gpui::StyleRefinement>| {
        if let Some(own) = rung.and_then(|r| r.vn_outline) {
            ring = Some(own);
        }
    };
    if let Some((anchor, rung)) = &cs.group_hover {
        if tree::is_hovered(*anchor as u32) {
            over(Some(rung));
        }
    }
    if tree::is_hovered(id) {
        over(cs.hover.as_deref());
    }
    if let Some(group) = &cs.group_focus {
        let mut folded = gpui::StyleRefinement::default();
        group.fold(&mut folded, |key, state| focus_holds(t, key as u32, state));
        over(Some(&folded));
    }
    for (rung, state) in [
        (&cs.focus_within, I::FocusWithin),
        (&cs.focus, I::Focus),
        (&cs.focus_visible, I::FocusVisible),
    ] {
        if focus_holds(t, id, state) {
            over(rung.as_deref());
        }
    }
    if let Some((anchor, rung)) = &cs.group_active {
        if active_holds(t, *anchor as u32) {
            over(Some(rung));
        }
    }
    if active_holds(t, id) {
        over(cs.active.as_deref());
    }
    ring
}

fn css_rgb(c: gpui::Hsla) -> String {
    if let Some(above) = sk_css::css_above_white(c) {
        return above;
    }
    let c = gpui::Rgba::from(c);
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (ch(c.r), ch(c.g), ch(c.b));
    if c.a >= 1.0 {
        format!("rgb({r}, {g}, {b})")
    } else {
        let a = (c.a.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        format!("rgba({r}, {g}, {b}, {a})")
    }
}

fn transform_text(t: Option<gpui::TransformSpec>) -> String {
    t.map(sk_css::transform_css)
        .unwrap_or_else(|| "none".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop(id: u32, name: &str) -> String {
        let head = format!("{name}=");
        computed_style(id)
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix(head.as_str()).map(str::to_string))
            .unwrap_or_default()
    }

    #[test]
    fn document_queries_include_the_document_element_but_element_queries_exclude_self() {
        let (root, child) = tree::with_tree(|tree| {
            let root = tree.create_root();
            tree.set_class(root, "match");
            let tag = tree.intern("div");
            let child = tree.create_element(tag);
            tree.set_class(child, "match");
            tree.insert(child, root, 0);
            (root, child)
        });
        assert_eq!(
            query(".match", root, QueryMode::Document).unwrap(),
            vec![root, child]
        );
        assert_eq!(
            query(".match", root, QueryMode::Descendants).unwrap(),
            vec![child]
        );
        assert_eq!(
            query(":root", root, QueryMode::Document).unwrap(),
            vec![root]
        );
        assert!(query(":root", root, QueryMode::Descendants)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn computed_filters_read_the_running_transition() {
        let id = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let id = t.create_element(div);
            t.insert(id, root, 0);
            id
        });
        tree::set_engine(sk_css::Engine::compile(
            "div { color: red; transition: backdrop-filter 1s linear 60s, filter 1s linear 60s;
                   backdrop-filter: blur(4px) saturate(0.5);
                   filter: grayscale(50%) drop-shadow(0 1px 2px) }
             .on { backdrop-filter: blur(12px) saturate(2); filter: none }
             .url { filter: url(#f) }
             @keyframes dim { from { filter: brightness(0.5) } to { filter: brightness(0) } }
             .dim { filter: url(#f); animation: dim 1s paused }",
        ));
        tree::restyle_all();
        tree::with_tree(|t| t.set_class(id, "on"));
        tree::flush_pending_style();
        assert_eq!(prop(id, "backdrop-filter"), "blur(4px) saturate(0.5)");
        assert_eq!(
            prop(id, "filter"),
            "grayscale(0.5) drop-shadow(rgb(255, 0, 0) 0px 1px 2px)"
        );
        tree::with_tree(|t| t.set_class(id, "url"));
        tree::flush_pending_style();
        assert_eq!(prop(id, "filter"), "url(\"#f\")");
        tree::with_tree(|t| t.set_class(id, "dim"));
        tree::flush_pending_style();
        assert_eq!(prop(id, "filter"), "brightness(0.5)");
    }

    #[test]
    fn computed_style_reports_a_colour_above_sdr_white_as_srgb() {
        let lit = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let lit = t.create_element(div);
            t.insert(lit, root, 0);
            t.set_class(lit, "lit");
            lit
        });
        tree::set_engine(sk_css::Engine::compile(
            ".lit { color: color(srgb 1.5 0.5 0.25 / 0.5) }",
        ));
        tree::restyle_all();
        assert_eq!(prop(lit, "color"), "color(srgb 1.5 0.5 0.25 / 0.5)");
    }

    #[test]
    fn computed_style_reports_the_inherited_font_size_and_color() {
        let (outer, inner, bare) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let outer = t.create_element(div);
            t.insert(outer, root, 0);
            t.set_class(outer, "outer");
            let inner = t.create_element(div);
            t.insert(inner, outer, 0);
            let bare = t.create_element(div);
            t.insert(bare, root, 1);
            (outer, inner, bare)
        });
        tree::set_engine(sk_css::Engine::compile(
            ".outer { font-size: 20px; color: rgba(255, 0, 0, 0.5) }",
        ));
        tree::restyle_all();
        assert_eq!(prop(outer, "font-size"), "20px");
        assert_eq!(prop(inner, "font-size"), "20px", "inherited from .outer");
        assert_eq!(prop(inner, "color"), "rgba(255, 0, 0, 0.5)");
        assert_eq!(
            prop(bare, "font-size"),
            format!("{}px", sk_css::rem_basis())
        );
        assert_eq!(prop(bare, "color"), "rgb(0, 0, 0)");
        for name in [
            "width",
            "height",
            "position",
            "direction",
            "animation-name",
            "transition-delay",
            "transition-duration",
        ] {
            assert!(!prop(inner, name).is_empty(), "{name}");
        }
    }

    #[test]
    fn computed_touch_action_is_canonical_and_inherits_only_when_asked() {
        let (outer, inherits, plain, both) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let outer = t.create_element(div);
            t.insert(outer, root, 0);
            t.set_class(outer, "outer");
            let inherits = t.create_element(div);
            t.insert(inherits, outer, 0);
            t.set_class(inherits, "inherits");
            let plain = t.create_element(div);
            t.insert(plain, outer, 1);
            let both = t.create_element(div);
            t.insert(both, root, 1);
            t.set_class(both, "both");
            (outer, inherits, plain, both)
        });
        tree::set_engine(sk_css::Engine::compile(
            ".outer { touch-action: pinch-zoom pan-y pan-left } .inherits { touch-action: inherit } \
             .both { touch-action: pan-y pinch-zoom pan-x }",
        ));
        tree::restyle_all();
        assert_eq!(prop(outer, "touch-action"), "pan-left pan-y pinch-zoom");
        assert_eq!(prop(inherits, "touch-action"), "pan-left pan-y pinch-zoom");
        assert_eq!(prop(plain, "touch-action"), "auto", "not inherited");
        assert_eq!(prop(both, "touch-action"), "manipulation");
    }

    #[test]
    fn computed_animation_none_cancels_presence_and_preserves_mixed_list_slots() {
        let (single, mixed) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let single = t.create_element(div);
            t.set_class(single, "single");
            t.insert(single, root, 0);
            let mixed = t.create_element(div);
            t.set_class(mixed, "mixed");
            t.insert(mixed, root, 1);
            (single, mixed)
        });
        tree::set_engine(sk_css::Engine::compile(
            "@keyframes spin { from { opacity: 0 } to { opacity: 1 } } \
             @keyframes fade { from { opacity: 1 } to { opacity: 0 } } \
             .single { animation-name: spin; animation-duration: 250ms; animation-fill-mode: forwards } \
             .mixed { animation-name: none, spin, none, fade; animation-duration: 100ms, 300ms; animation-delay: 20ms }",
        ));
        tree::restyle_all();
        assert_eq!(prop(single, "animation-name"), "spin");
        assert_eq!(prop(mixed, "animation-name"), "none, spin, none, fade");
        assert_eq!(prop(mixed, "animation-duration"), "0.1s, 0.3s, 0.1s, 0.3s");
        assert_eq!(prop(mixed, "animation-delay"), "0.02s, 0.02s, 0.02s, 0.02s");

        // The none slot keeps the other components, but must serialize the literal keyword so it
        // does not wait for animationend from an inert animation.
        tree::with_tree(|t| {
            let name = t.intern("animation-name");
            t.set_style(single, name, "none".into());
        });
        tree::restyle_all();
        assert_eq!(prop(single, "animation-name"), "none");
        assert_eq!(prop(single, "animation-duration"), "0.25s");
        assert_eq!(prop(single, "animation-fill-mode"), "forwards");
    }

    #[test]
    fn computed_timelines_read_back_and_have_initial_values() {
        let (plain, own) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let plain = t.create_element(div);
            t.insert(plain, root, 0);
            let own = t.create_element(div);
            t.set_class(own, "own");
            t.insert(own, root, 1);
            (plain, own)
        });
        tree::set_engine(sk_css::Engine::compile(
            ".own { animation: a, b 2s; animation-timeline: view(inline), --x; \
             animation-range: entry exit, 10px; view-timeline: --v x 5px, --w; timeline-scope: --x }",
        ));
        tree::restyle_all();
        for (name, initial, value) in [
            ("animation-timeline", "auto", "view(inline), --x"),
            ("animation-range", "normal", "entry exit, 10px"),
            ("animation-range-start", "normal", "entry, 10px"),
            ("animation-range-end", "normal", "exit, normal"),
            ("animation-duration", "0s", "auto, 2s"),
            ("scroll-timeline-name", "none", "none"),
            ("view-timeline-name", "none", "--v, --w"),
            ("view-timeline-axis", "block", "x, block"),
            ("view-timeline-inset", "auto", "5px, auto"),
            ("timeline-scope", "none", "--x"),
        ] {
            assert_eq!(prop(plain, name), initial, "{name}");
            assert_eq!(prop(own, name), value, "{name}");
        }
    }

    #[test]
    fn computed_scale_preserves_identity_and_independent_axes() {
        let nodes = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            ["off", "identity", "axes"].map(|class| {
                let id = t.create_element(div);
                t.set_class(id, class);
                t.insert(id, root, 0);
                id
            })
        });
        tree::set_engine(sk_css::Engine::compile(
            ".off{scale:none}.identity{scale:100%}.axes{scale:125% 2}",
        ));
        tree::restyle_all();
        for (id, expected) in nodes.into_iter().zip(["none", "1", "1.25 2"]) {
            assert_eq!(prop(id, "scale"), expected);
        }
    }

    #[test]
    fn computed_box_edges_resolve_to_px() {
        let (boxed, bare) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let boxed = t.create_element(div);
            t.set_class(boxed, "boxed");
            t.insert(boxed, root, 0);
            let bare = t.create_element(div);
            t.insert(bare, root, 1);
            (boxed, bare)
        });
        tree::set_engine(sk_css::Engine::compile(
            ".boxed { padding: 4px 1rem; margin: 3px auto 0; border-top: 2px solid red }",
        ));
        tree::restyle_all();
        let rem = format!("{}px", sk_css::rem_basis());
        assert_eq!(prop(boxed, "padding-top"), "4px");
        assert_eq!(prop(boxed, "padding-left"), rem);
        assert_eq!(prop(boxed, "margin-top"), "3px");
        assert_eq!(prop(boxed, "margin-right"), "0px", "auto");
        assert_eq!(prop(boxed, "border-top-width"), "2px");
        assert_eq!(prop(boxed, "border-bottom-width"), "0px");
        for name in ["padding-bottom", "margin-left", "border-left-width"] {
            assert_eq!(prop(bare, name), "0px", "{name}");
        }
    }

    #[test]
    fn computed_overflow_pairs_the_axes_and_reports_auto_and_clip() {
        let (list, wide, cut, plain) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let mut make = |class: &str, at: u32| {
                let n = t.create_element(div);
                t.insert(n, root, at);
                if !class.is_empty() {
                    t.set_class(n, class);
                }
                n
            };
            (
                make("list", 0),
                make("wide", 1),
                make("cut", 2),
                make("", 3),
            )
        });
        tree::set_engine(sk_css::Engine::compile(
            ".list { overflow-y: auto } .wide { overflow-x: hidden } .cut { overflow-x: clip }",
        ));
        tree::restyle_all();
        let axes = |id| {
            [
                prop(id, "overflow-x"),
                prop(id, "overflow-y"),
                prop(id, "overflow"),
            ]
        };
        assert_eq!(axes(list), ["auto", "auto", "auto"]);
        assert_eq!(axes(wide), ["hidden", "auto", "hidden auto"]);
        assert_eq!(axes(cut), ["clip", "visible", "clip visible"]);
        assert_eq!(axes(plain), ["visible", "visible", "visible"]);
        let x = tree::with_tree(|t| {
            t.node(list)
                .and_then(|n| n.computed.as_ref())
                .map(|cs| cs.base.overflow.x)
        });
        assert_eq!(x, Some(Some(gpui::Overflow::Scroll)));
    }
}
